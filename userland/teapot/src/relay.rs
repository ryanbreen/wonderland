//! One request at another server: the connection, the request on its way there, and the answer
//! on its way back.
use crate::{
    body::Intake,
    cache::Entry,
    caching::{Caching, Kept, Step},
    conf::*,
    conn::is_missing,
    content::{self, weigh},
    fastcgi::{self, Records},
    grpc::Link,
    inner::Inner,
    listen::Address,
    log::{cause, failure, shown},
    memcached::Item,
    outward::trouble,
    proxy::{framing, next, Framing, Head, Pass, Target},
    request::Length,
    resolver::{self, Answer, Waiter},
    saving::Saving,
    serve::{Exchange, Outcome, Piece, Reply},
    spool::Spool,
    units,
    upstream::{Choice, Group, Net, Peer, Rootless, Socket, Start, Use},
};
use bu_sys::events::Interest;
use std::{
    fs::File,
    io,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// What the variables say of one server that a request had.
#[derive(Clone, Default)]
pub struct Attempt {
    pub address: String,
    pub status: Option<u16>,
    pub sent: u64,
    pub received: u64,
    /// The bytes of the body, with those that frame its chunks.
    pub length: u64,
    pub connected: Option<Duration>,
    pub answered: Option<Duration>,
    pub ended: Option<Duration>,
    /// Whether it begins a list of its own, behind a new URI.
    pub is_first: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The body of the request has to be here first.
    Body,
    /// A cache may have the answer, or get it from another request.
    Cache,
    /// The name of the server has to have an address.
    Resolve,
    Connect,
    /// The connection is there, and TLS begins.
    Greet,
    Talk,
    /// The head of the answer went on, and its body follows.
    Relay,
    /// Both sides speak another protocol.
    Tunnel,
    /// All of the answer is here, or no more of it comes.
    Over,
    Broken,
}

impl Stage {
    /// Whether the server may have some of the request.
    fn has_request(self) -> bool {
        !matches!(
            self,
            Self::Body | Self::Cache | Self::Resolve | Self::Connect | Self::Greet
        )
    }
}

/// What the bytes of a connection come in, for a server that does not speak plain HTTP.
enum Inside {
    Records(Records),
    Frames(Box<Link>),
    Item(Item),
}
impl Inside {
    /// Where more bytes of the connection go.
    fn end(&mut self) -> &mut Vec<u8> {
        match self {
            Self::Records(own) => own.end(),
            Self::Frames(own) => own.end(),
            Self::Item(own) => own.end(),
        }
    }
    /// Whether the server has said all of its answer, and whether that is over.
    fn has_all(&self) -> bool {
        match self {
            Self::Records(own) => own.has_all(),
            Self::Frames(own) => own.is_over(),
            Self::Item(own) => own.has_all(),
        }
    }
    fn is_over(&self) -> bool {
        match self {
            Self::Records(own) => own.is_over(),
            Self::Frames(own) => own.is_over(),
            Self::Item(own) => own.is_over(),
        }
    }
    fn is_free(&self) -> bool {
        match self {
            Self::Records(own) => own.is_free(),
            Self::Frames(own) => own.is_free(),
            Self::Item(own) => own.is_over() && !own.is_wrong(),
        }
    }
    /// Why no head comes, if what is here has no whole one.
    fn no_head(&self) -> Option<String> {
        match self {
            Self::Records(own) => own.no_head(),
            Self::Frames(own) => own.fault().map(str::to_owned),
            Self::Item(_) => None,
        }
    }
    fn fault(&self) -> Option<&str> {
        match self {
            Self::Records(own) => own.fault(),
            // What comes behind the answer only costs the connection.
            Self::Frames(own) => own.fault().filter(|_| !own.is_over()),
            Self::Item(_) => None,
        }
    }
    /// The text for an answer that ends too early.
    fn too_short(&self) -> &'static str {
        match self {
            Self::Records(_) => "upstream prematurely closed FastCGI request",
            Self::Frames(_) => "upstream prematurely closed stream",
            Self::Item(_) => "upstream prematurely closed connection",
        }
    }
}

/// The largest part that is read or written at once.
const PART: usize = 1 << 16;
/// How much of a request goes out at once, and how much of an answer goes to a file.
const TURN: u64 = 1 << 20;
/// What came of a look for more of an answer.
pub enum Pulled {
    Some,
    /// Nothing is here now.
    Dry,
    End,
    Broken,
}

pub struct Relay {
    net: Option<Rc<Net>>,
    pass: Rc<Pass>,
    target: Target,
    lookup: Option<Waiter>,
    settings: Rc<Settings>,
    /// Those of them that are about a server of this kind.
    onward: Rc<Onward>,
    choice: Choice,
    number: Option<usize>,
    socket: Option<Socket>,
    use_: Use,
    /// Whether an earlier request had the connection.
    is_kept: bool,
    /// Whether the next one has to be new, since the server closed one that was not.
    needs_new: bool,
    stage: Stage,
    /// When the first attempt began, and when this one did.
    first: Instant,
    began: Instant,
    /// When something has to have happened.
    until: Option<Instant>,
    /// When a gRPC server whose answer has begun has to have taken more of the request.
    stuck: Option<Instant>,
    /// Whether proxy_limit_rate lets the server wait until then.
    is_paused: bool,
    tries: usize,
    /// Whether the next attempt is the first one for its URI.
    is_first: bool,
    /// Whether the body of the request goes on while it comes in, and is not kept.
    is_streamed: bool,
    /// Empty until the request begins, unless the loss of its body settled it before.
    method: Vec<u8>,
    /// Whether another server may get what one has seen, as proxy_next_upstream has it.
    is_idempotent: bool,
    /// Whether the same server may get the request twice.
    is_repeatable: bool,
    is_head: bool,
    /// Whether the request asks for another protocol.
    upgrades: bool,
    framing: Framing,
    /// How many bytes the body has by the head, if that says so, and how many of them are in `out`, or
    /// out.
    size: Option<u64>,
    passed: u64,
    /// A body that proxy_set_body has in place of that of the client.
    own_body: Option<Vec<u8>>,
    /// The bytes that go out next, and how many of them did.
    out: Vec<u8>,
    gone: usize,
    /// Whether all of the request is in there, or out.
    is_all: bool,
    /// Whether a body in a file goes out from there.
    uses_sendfile: bool,
    /// Whether the server gets no more of it.
    is_cut: bool,
    /// Whether the time for the answer runs, since all is out.
    has_sent: bool,
    /// Whether what came lets more go out: an answer to it, or more of the body.
    has_news: bool,
    /// What came and was not looked at.
    pub input: Vec<u8>,
    /// What that is inside of, and how many bytes came with the head.
    inside: Option<Inside>,
    head: u64,
    frames: Intake,
    /// Whether the end of the connection is the end of the answer.
    ends_with_it: bool,
    /// Whether more came than the head says.
    has_surplus: bool,
    may_keep: bool,
    pub spool: Spool,
    cache: Option<Caching>,
    /// The file that the answer becomes.
    saving: Option<Saving>,
    is_buffered: bool,
    rate: u64,
    /// Whether the server ended a conversation.
    pub has_ended: bool,
    /// The turn that this one had last, and how many bytes came in it.
    turn: (u64, usize),
}

/// Why an attempt fails.
struct Failure {
    kind: u16,
    status: u16,
    level: Level,
    text: String,
}
impl Failure {
    fn new(kind: u16, level: Level, text: impl Into<String>) -> Self {
        Self {
            kind,
            status: if kind == next::TIMEOUT { 504 } else { 502 },
            level,
            text: text.into(),
        }
    }
}
pub const TIMED_OUT: i32 = if cfg!(target_os = "macos") { 60 } else { 110 };
pub fn timed_out() -> String {
    let error = io::Error::from_raw_os_error(TIMED_OUT);
    format!("upstream timed out ({})", cause(&error))
}
const BAD_CHUNKS: &str = "upstream sent invalid chunked response";
pub const HANDSHAKE: &str = " while SSL handshaking to upstream";
const SENDS: &str = "sending request to upstream";
const READS_HEAD: &str = "reading response header from upstream";

/// Look for the addresses of a server that only a request names, with a question that may be under
/// way, the time when that ends, and how long it can take. False means that they are not known yet.
pub fn resolve(
    target: &mut Target,
    (lookup, until, time): (&mut Option<Waiter>, &mut Option<Instant>, Duration),
    net: &Rc<Net>,
    owner: u64,
) -> Result<bool, String> {
    let Some((resolver, url)) = &target.unknown else {
        return Ok(true);
    };
    let answer = match lookup {
        Some(waiter) => waiter.lookup.answer(),
        None => {
            *until = Some(time)
                .filter(|time| !time.is_zero())
                .map(|time| Instant::now() + time);
            Some(resolver.ask(net, &url.host, owner))
        }
    };
    let is_late = until.is_some_and(|until| until <= Instant::now());
    let why = match answer {
        Some(Answer::Addresses(list)) => {
            let port = url.port();
            let address = |ip| Address::Net((ip, port).into());
            let peers = list.into_iter().map(address).map(Peer::new).collect();
            target.group = Rc::new(Group::of(url, peers));
            (*lookup, *until) = (None, None);
            return Ok(true);
        }
        Some(Answer::Later(waiter)) => {
            *lookup = Some(waiter);
            return Ok(false);
        }
        Some(Answer::Nothing(code)) => resolver::reason(code),
        Some(Answer::Name(_)) => resolver::reason(resolver::NO_NAME),
        None if is_late => format!("{TIMED_OUT}: Operation timed out"),
        None => return Ok(false),
    };
    let host = url.host.strip_suffix(b".").unwrap_or(&url.host);
    let host = shown(&host.to_ascii_lowercase());
    Err(format!("{host} could not be resolved ({why})"))
}
/// The same where this side did not get the address that it was to come from.
fn rootless(error: &io::Error) -> Option<(Level, String)> {
    let own = error.get_ref()?.downcast_ref::<Rootless>()?;
    let text = format!("{own} while connecting to upstream");
    Some((own.0, text))
}
/// What the log says of a server that takes no connection.
pub fn not_connected(address: &Address, error: &io::Error) -> (Level, String) {
    if let Some(own) = rootless(error) {
        return own;
    }
    let to = match address {
        Address::Local(_) => format!(" to {address}"),
        Address::Net(_) => String::new(),
    };
    let level = match error.kind() {
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::TimedOut => Level::Error,
        _ => Level::Crit,
    };
    let cause = cause(error);
    (
        level,
        format!("connect(){to} failed ({cause}) while connecting to upstream"),
    )
}

impl Exchange {
    /// Give the request to another server.
    pub fn proxy(&mut self, pass: &Rc<Pass>) -> Outcome {
        // What a cache said of another place counts no more.
        (self.kept, self.known) = (None, [None, None]);
        let is_read = matches!(&self.method[..], b"GET" | b"HEAD");
        if pass.protocol == Protocol::Memcached && !is_read {
            return Outcome::Status(405);
        }
        let target = match self.target(pass) {
            Ok(target) => target,
            Err(code) => return Outcome::Status(code),
        };
        let settings = self.settings();
        let method = match self.have_body(&settings, pass.protocol) {
            Ok(method) => method.unwrap_or_default(),
            Err(code) => return Outcome::Status(code),
        };
        self.has_upload = true;
        self.upload.rewind();
        let onward = Rc::clone(settings.onward(pass.protocol));
        let now = Instant::now();
        self.upstream = Some(Box::new(Relay {
            net: None,
            choice: Choice::default(),
            pass: Rc::clone(pass),
            target,
            lookup: None,
            number: None,
            socket: None,
            use_: Use {
                since: now,
                requests: 0,
            },
            is_kept: false,
            needs_new: false,
            stage: Stage::Body,
            first: now,
            began: now,
            until: None,
            stuck: None,
            is_paused: false,
            tries: 0,
            is_first: true,
            is_streamed: false,
            uses_sendfile: false,
            method,
            is_idempotent: false,
            is_repeatable: false,
            is_head: false,
            upgrades: false,
            framing: Framing::None,
            size: None,
            passed: 0,
            own_body: None,
            out: Vec::new(),
            gone: 0,
            is_all: false,
            is_cut: false,
            has_sent: false,
            has_news: false,
            input: Vec::new(),
            inside: None,
            head: 0,
            frames: Intake::default(),
            ends_with_it: false,
            has_surplus: false,
            may_keep: false,
            spool: Spool::default(),
            cache: None,
            saving: None,
            is_buffered: onward.buffering,
            rate: onward.limit_rate,
            has_ended: false,
            turn: (0, 0),
            settings,
            onward,
        }));
        // What came while limit_req let the request wait can be more than has room.
        match self.make_room() {
            Ok(()) => Outcome::Upstream,
            Err(code) => self.lose_body(code),
        }
    }
    /// Go on with the request at the other server until its answer begins. Nothing means that
    /// something has to happen first.
    pub fn fetch(&mut self, net: &Rc<Net>, owner: u64) -> Option<Outcome> {
        if let Some(whole) = self.whole.take() {
            return self.go_on_whole(whole);
        }
        if let Some(outcome) = self.end_work(owner) {
            return outcome;
        }
        if let Some(outcome) = self.go_first(net, owner) {
            return outcome;
        }
        let mut upstream = self.upstream.take()?;
        let outcome = upstream.go(self, net, owner);
        match outcome {
            None | Some(Outcome::Reply(_)) => self.upstream = Some(upstream),
            Some(_) if upstream.is_storing() => upstream.go_alone(self),
            Some(_) => upstream.leave(self),
        }
        outcome
    }
    /// Look for more of the body of the answer, and wait for it if there is none.
    pub fn pull(&mut self) -> Pulled {
        let Some(mut upstream) = self.upstream.take() else {
            return Pulled::End;
        };
        let pulled = upstream.pull(self);
        self.upstream = Some(upstream);
        pulled
    }
    /// Take what the server has while the client has no room for it.
    pub fn absorb(&mut self) {
        self.absorb_part();
        self.absorb_own();
    }
    /// The same for the server of the body while a part around it is awaited.
    pub fn absorb_own(&mut self) {
        if let Some(mut upstream) = self.upstream.take() {
            upstream.absorb(self);
            self.upstream = Some(upstream);
        }
    }
    /// When to go on even if nothing happens.
    pub fn wake(&self) -> Option<Instant> {
        let own = self.upstream.iter().flat_map(|own| [own.until, own.stuck]);
        let whole = self.whole.as_ref().and_then(|own| own.until);
        own.flatten().chain(whole).chain(self.wake_beside()).min()
    }
    pub fn is_late(&self) -> bool {
        self.wake().is_some_and(|until| until <= Instant::now())
    }
    /// Whether more of the answer may come.
    pub fn is_relaying(&self) -> bool {
        self.has_part() || self.has_server()
    }
    /// Whether the answer to HEAD is from another server, which leaves its body out.
    pub fn has_only_head(&self) -> bool {
        self.is_head() && self.upstream.as_deref().is_some_and(|own| own.is_head)
    }
    fn has_server(&self) -> bool {
        let is_open = |own: &Relay| !matches!(own.stage, Stage::Over | Stage::Broken);
        self.upstream.as_deref().is_some_and(is_open)
    }
    /// Whether the client has all of the body, and the server only says that it is over.
    pub fn has_whole_item(&self) -> bool {
        let is_whole = |own: &Relay| {
            let is_here = matches!(&own.inside, Some(Inside::Item(item)) if item.has_all());
            is_here && own.spool.len() == 0
        };
        self.upstream.as_deref().is_some_and(is_whole)
    }
    /// Whether all of the answer went on.
    pub fn is_drained(&self) -> bool {
        let is_over = |own: &Relay| own.stage == Stage::Over && own.spool.len() == 0;
        self.upstream.as_deref().is_none_or(is_over)
    }
    pub fn is_buffered(&self) -> bool {
        self.upstream.as_deref().is_none_or(|own| own.is_buffered)
    }
    /// Whether the server waits for more of the body of the request than is here.
    pub fn needs_body(&self) -> bool {
        (self.has_server() || self.is_gathering()) && !self.is_uploaded
    }
    /// Whether there is room for more of it.
    pub fn takes_body(&self) -> bool {
        self.needs_body() && self.upload.held() <= self.settings().client_body_buffer_size
    }
    /// Take a part of the body of the request. The error is the code of the answer to a body
    /// that is too large, or that finds no room.
    pub fn take_body(&mut self, bytes: &[u8], has_ended: bool) -> Result<(), u16> {
        if self.request.body == Length::Nothing {
            return Ok(());
        }
        self.is_uploaded = has_ended;
        if bytes.is_empty() {
            return Ok(());
        }
        let settings = self.settings();
        let most = settings.client_max_body_size;
        let size = self.uploaded + bytes.len() as u64;
        if self.request.body == Length::Chunked && most != 0 && size > most {
            let text = format!(
                "client intended to send too large chunked body: {}+{} bytes",
                self.uploaded,
                bytes.len()
            );
            self.log(Level::Error, &text);
            self.closes = true;
            return Err(413);
        }
        self.uploaded = size;
        self.upload.put(bytes);
        // One that came whole along with its head is there already.
        if has_ended && size == bytes.len() as u64 {
            return Ok(());
        }
        self.make_room()
    }
    /// Move a body that is too large for the memory to a file, so that more of it can come. A
    /// server that gets it as it comes takes it out of memory.
    pub fn make_room(&mut self) -> Result<(), u16> {
        let settings = self.settings();
        if settings.client_body_in_file_only != Filed::Off {
            self.upload.show_name();
        }
        let body = self.request.body;
        let is_kept = |own: &Relay| own.stage == Stage::Body && own.needs_whole(body);
        if self.upload.held() <= settings.client_body_buffer_size
            || !self.is_gathering() && !self.upstream.as_deref().is_some_and(is_kept)
        {
            return Ok(());
        }
        let folder = &settings.client_body_temp_path;
        match self.upload.spill(&folder.0, u64::MAX) {
            Ok(Some(path)) => {
                let text = "a client request body is buffered to a temporary file";
                self.log(Level::Warn, &format!("{text} {}", shown(&path)));
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(error) => {
                self.log(Level::Crit, &failure("open()", &folder.0, &error));
                Err(500)
            }
        }
    }
    /// Have all of the body in a file, where client_body_in_file_only says so. The error is a code.
    pub fn file_body(&mut self) -> Result<(), u16> {
        let settings = self.settings();
        let stays = match settings.client_body_in_file_only {
            Filed::Off => return Ok(()),
            filed => filed == Filed::On,
        };
        if !self.is_uploaded || self.request.body == Length::Nothing {
            return Ok(());
        }
        self.upload.show_name();
        let folder = &settings.client_body_temp_path.0;
        let filed = self.upload.file_all(folder, stays);
        filed.map_err(|error| {
            self.log(Level::Crit, &failure("open()", folder, &error));
            500
        })
    }
    /// Whether the request goes on without its client. The server that has it now decides, and
    /// that can be the one of auth_request.
    pub fn goes_on_alone(&self) -> bool {
        if let Some(question) = self.question() {
            return question.goes_on_alone();
        }
        let upstream = self.upstream.as_deref();
        upstream.is_some_and(|own| own.onward.ignore_client_abort)
    }
    /// What the server was asked for when the client went away.
    pub fn doing(&self) -> &'static str {
        match self.upstream.as_ref().map(|own| own.stage) {
            Some(Stage::Connect) => " while connecting to upstream",
            Some(Stage::Greet) => HANDSHAKE,
            Some(Stage::Talk) => " while sending request to upstream",
            Some(Stage::Relay) => " while reading upstream",
            _ => self.doing_beside(),
        }
    }
    /// Throw away what is here of the answer, and say how much that was.
    pub fn pass_over(&mut self) -> u64 {
        self.upstream.as_mut().map_or(0, |upstream| {
            let size = upstream.spool.len();
            upstream.spool.clear();
            size
        })
    }
    /// Whether the request is still on its way in.
    pub fn is_in_body(&self) -> bool {
        self.needs_body() || matches!(&self.upstream, Some(own) if own.stage == Stage::Body)
    }
    pub fn has_tunnel(&self) -> bool {
        matches!(&self.upstream, Some(own) if own.stage == Stage::Tunnel)
    }
    /// Give up the connection to the server.
    pub fn end_upstream(&mut self) {
        match self.upstream.take() {
            Some(upstream) if upstream.is_storing() || upstream.may_store(self) => {
                upstream.go_alone(self);
            }
            Some(mut upstream) => upstream.leave(self),
            None => (),
        }
    }
    /// The next part of an answer that goes to a cache, where it is large: the file, and from where
    /// to where.
    pub fn kept_part(&mut self) -> Option<(Arc<File>, u64, u64)> {
        if !self.upstream.as_deref().is_some_and(Relay::is_storing) {
            return None;
        }
        self.pull();
        let mut upstream = self.upstream.take()?;
        let part = upstream.kept_part(self);
        self.upstream = Some(upstream);
        part
    }
    /// Whether the answer goes to a cache, with or without the client.
    pub fn is_storing(&self) -> bool {
        let is_storing = |own: &Relay| own.is_storing() || own.may_store(self);
        self.upstream.as_deref().is_some_and(is_storing)
    }
}

/// Have a buffer that another request is done with, in place of none.
fn have_buffer(net: &Option<Rc<Net>>, buffer: &mut Vec<u8>) {
    if let Some(net) = net.as_ref().filter(|_| buffer.capacity() == 0) {
        *buffer = net.buffer();
    }
}
/// The protocols that all the Upgrade fields name: RFC 9110 sections 5.3 and 7.8.
fn protocols<'a>(fields: impl Iterator<Item = (&'a [u8], &'a [u8])>) -> Vec<Vec<u8>> {
    let own = fields.filter(|(name, _)| name.eq_ignore_ascii_case(b"upgrade"));
    let names = own.flat_map(|(_, list)| list.split(|byte| *byte == b','));
    let names = names.map(|name| name.trim_ascii().to_ascii_lowercase());
    names.filter(|name| !name.is_empty()).collect()
}
/// Whether a server chose a protocol, and none that the client did not ask for.
fn is_among(chosen: &[Vec<u8>], asked: &[Vec<u8>]) -> bool {
    !chosen.is_empty() && chosen.iter().all(|name| asked.contains(name))
}
#[test]
fn a_protocol_that_was_asked_for() {
    let list =
        |lines: &[&str]| protocols(lines.iter().map(|line| (&b"Upgrade"[..], line.as_bytes())));
    let is_right = |chosen: &[&str], asked: &[&str]| is_among(&list(chosen), &list(asked));
    assert!(is_right(&["WebSocket"], &["h2c, websocket"]));
    assert!(is_right(&["websocket"], &["h2c", "websocket"]));
    assert!(!is_right(&["h2c"], &["websocket"]));
    assert!(!is_right(&["websocket, h2c"], &["websocket"]));
    assert!(!is_right(&["websocket", "h2c"], &["websocket"]));
    assert!(!is_right(&[""], &["websocket"]));
}
/// Whether a request does the same when it comes twice: the methods that RFC 9110 section 9.2.2 has
/// for that, and those of WebDAV that only read. A server that closes a connection may have done
/// what the request asks for, and a second MOVE, for example, would not find its file.
fn is_repeatable(method: &[u8]) -> bool {
    matches!(
        method,
        b"GET" | b"HEAD" | b"OPTIONS" | b"TRACE" | b"PUT" | b"DELETE"
    ) || matches!(method, b"PROPFIND" | b"REPORT" | b"SEARCH")
}
/// Note something of the present attempt.
fn note(x: &mut Exchange, act: impl FnOnce(&mut Attempt)) {
    if let Some(attempt) = x.attempts.last_mut() {
        act(attempt);
    }
}

impl Relay {
    fn is_storing(&self) -> bool {
        let is_kept = self.cache.as_ref().is_some_and(Caching::is_storing);
        self.stage == Stage::Relay && (is_kept || self.saving.is_some())
    }
    /// Whether a server has the request, and its answer may be one for a cache.
    fn may_store(&self, x: &Exchange) -> bool {
        matches!(self.stage, Stage::Connect | Stage::Greet | Stage::Talk)
            && (self.onward.has_store() || self.cache.as_ref().is_some_and(Caching::may_store))
            && self.is_buffered
            && x.request.body == Length::Nothing
    }
    /// Go on beside the client, or without it, for the cache.
    fn go_alone(mut self: Box<Self>, x: &mut Exchange) {
        let Some(net) = self.net.clone() else {
            return self.leave(x);
        };
        self.spool.clear();
        let has_head = self.stage == Stage::Relay;
        // The server answered before it had the whole body, and gets no more of it.
        self.is_cut |= has_head && !self.is_all;
        let since = self.began.elapsed();
        let rest = Inner::rest(x, net, self, has_head);
        note(x, |attempt| attempt.ended = Some(since));
        x.add_beside(rest);
    }
    /// A large part of what is here, which the file of the cache has as well.
    fn kept_part(&mut self, x: &Exchange) -> Option<(Arc<File>, u64, u64)> {
        let size = self.spool.len();
        if size < PART as u64 / 2 {
            return None;
        }
        // Without it, the client still gets all of this from memory.
        let (file, end) = self.whole(x)?;
        self.spool.clear();
        Some((Arc::new(file), end - size, end))
    }
    /// The file of a cache, or the one that the answer becomes, and how much is in it.
    fn whole(&mut self, x: &Exchange) -> Option<(File, u64)> {
        let whole = match (&mut self.cache, &mut self.saving) {
            (Some(cache), _) => cache.whole(x),
            (None, Some(saving)) => match saving.whole() {
                Ok(whole) => Some(whole),
                Err(error) => {
                    self.lose_file(x, &error);
                    None
                }
            },
            (None, None) => None,
        };
        let (file, size) = whole?;
        Some((file.try_clone().ok()?, size))
    }
    /// Put a part of the body where the answer is kept.
    fn keep_part(&mut self, x: &Exchange, start: usize) {
        let part = &self.spool.end()[start..];
        if let Some(cache) = &mut self.cache {
            cache.put(x, part);
        }
        if let Some(Err(error)) = self.saving.as_mut().map(|saving| saving.put(part)) {
            self.lose_file(x, &error);
        }
    }
    /// Go on without the file that the answer was to become.
    fn lose_file(&mut self, x: &Exchange, error: &io::Error) {
        x.log(
            Level::Crit,
            &failure("write()", &self.onward.temp_path.0, error),
        );
        self.saving = None;
    }
    /// The answer is over, and stays where it is kept if all of it is here.
    fn end_keeping(&mut self, x: &Exchange, is_whole: bool) {
        if let Some(cache) = &mut self.cache {
            cache.end(x, is_whole);
        }
        if let Some(saving) = self.saving.take().filter(|_| is_whole) {
            saving.finish(x);
        }
    }
    /// Have events reach a request with another token.
    pub fn give(&mut self, owner: u64) {
        // Another lookup tells the new owner.
        self.lookup = None;
        if let Some(socket) = &mut self.socket {
            socket.give(Some(owner));
        }
    }
    fn leave(&mut self, x: &mut Exchange) {
        let since = self.began.elapsed();
        if self.tries > 0 {
            note(x, |attempt| {
                attempt.ended.get_or_insert(since);
            });
        }
        self.socket = None;
        if (x.is_inner || self.frames.is_done()) && self.stage == Stage::Relay {
            // What came of its answer was all that this server wanted.
            self.settle_server();
        }
        if let Some(number) = self.number.take() {
            self.target.group.forget(number);
        }
    }

    /// Whether all of the body has to be here before the server gets any of it.
    fn needs_whole(&self, body: Length) -> bool {
        // HTTP/1.0 has no chunks, so that the size has to be known.
        self.onward.request_buffering
            || body == Length::Chunked && self.settings.needs_size(self.pass.protocol)
    }
    fn go(&mut self, x: &mut Exchange, net: &Rc<Net>, owner: u64) -> Option<Outcome> {
        if self.stage == Stage::Body {
            if self.needs_whole(x.request.body) {
                if !x.is_uploaded {
                    return None;
                }
                if let Err(code) = x.file_body() {
                    return Some(Outcome::Status(code));
                }
            }
            self.stage = Stage::Cache;
        }
        if self.stage == Stage::Cache {
            if let Some(outcome) = self.look(x, net, owner) {
                return outcome;
            }
            (self.stage, self.until) = (Stage::Resolve, None);
        }
        if self.stage == Stage::Resolve {
            match self.resolve(x, net, owner) {
                Ok(true) => (),
                Ok(false) => return None,
                Err(code) => return Some(Outcome::Status(code)),
            }
            let scheme = self.target.scheme();
            x.toward = [scheme, &self.target.group.name[..], self.shown_uri()].concat();
            self.begin(x);
            self.net = Some(Rc::clone(net));
            self.number = self.target.group.pick(&mut self.choice);
            if self.number.is_none() {
                x.attempts.push(Attempt {
                    address: String::from_utf8_lossy(&self.target.group.name).into(),
                    status: Some(502),
                    ended: Some(Duration::ZERO),
                    is_first: true,
                    ..Attempt::default()
                });
                x.log(
                    Level::Error,
                    "no live upstreams while connecting to upstream",
                );
                return Some(
                    self.stale(x, next::ERROR, false)
                        .unwrap_or(Outcome::Status(502)),
                );
            }
            self.stage = Stage::Connect;
        }
        loop {
            let result = match self.stage {
                Stage::Connect if self.socket.is_none() => self.connect(x, net, owner),
                Stage::Connect | Stage::Greet | Stage::Talk => match self.talk(x) {
                    Ok(Some(head)) => match self.judge(x, head) {
                        Some(outcome) => return Some(outcome),
                        None => Ok(()),
                    },
                    Ok(None) if self.socket.is_some() && !std::mem::take(&mut self.has_news) => {
                        return None;
                    }
                    Ok(None) => Ok(()),
                    Err(failure) => Err(failure),
                },
                _ => return None,
            };
            if let Err(failure) = result {
                if let Some(outcome) = self.fail(x, failure) {
                    return Some(outcome);
                }
            }
        }
    }
    /// What the log has of the URI at the server.
    fn shown_uri(&self) -> &[u8] {
        match self.target.protocol {
            Protocol::Http => &self.target.uri,
            _ => b"",
        }
    }
    /// See what a cache has. Nothing means that the server gets the request.
    fn look(&mut self, x: &mut Exchange, net: &Rc<Net>, owner: u64) -> Option<Option<Outcome>> {
        if self.cache.is_none() {
            // $proxy_host is the same for all sockets.
            let name = &self.target.group.name;
            let host = match name.starts_with(b"unix:") {
                true => [&name[..], b":"].concat(),
                false => self.target.host.clone(),
            };
            let protocol = self.target.protocol;
            let address = || [self.target.scheme(), &host, &self.target.uri].concat();
            let address = || (protocol == Protocol::Http).then(address);
            match x.caching(&self.onward, protocol, address) {
                Ok(cache) => self.cache = cache,
                Err(code) => return Some(Some(Outcome::Status(code))),
            }
        }
        let cache = self.cache.as_mut()?;
        let aio = self.settings.aio.as_ref();
        Some(
            match cache.look(x, &self.onward, &mut net.room.borrow_mut(), (aio, owner)) {
                Step::Ask => return None,
                Step::Later => {
                    // The news of the thread comes, and no time has to be over before.
                    self.until = None;
                    None
                }
                Step::Wait(until) => {
                    self.until = Some(until);
                    None
                }
                Step::Give(kept, entry) => Some(self.give_kept(x, kept, *entry)),
                Step::Update(claim, entry) => {
                    if let Some(update) = Inner::update(x, net, &self.pass, claim) {
                        x.add_beside(update);
                    }
                    Some(self.give_kept(x, Kept::Stale, *entry))
                }
            },
        )
    }
    /// Answer with what a cache has.
    fn give_kept(&mut self, x: &mut Exchange, kept: Kept, entry: Entry) -> Outcome {
        x.kept = Some(kept);
        // Nothing has to come in time any more, neither the lock of another request nor an answer.
        (self.stage, self.cache, self.until) = (Stage::Over, None, None);
        let settings = Rc::clone(&self.settings);
        let mut reply = match self.dress(x, &entry.head) {
            Ok(reply) => reply,
            Err(outcome) => return outcome,
        };
        let is_whole = !entry.start.is_empty() && x.request.field("range").is_none();
        let piece = match is_whole {
            true => Piece::Bytes(entry.start),
            false => Piece::File(entry.from, entry.to),
        };
        reply.body.pieces = [piece].into();
        reply.body.file = Some(Arc::new(entry.file));
        match x.have_slices(reply) {
            Outcome::Reply(reply) => weigh(x, &settings, reply),
            outcome => outcome,
        }
    }
    /// Answer with what a cache has although its time is over, if a failure may have that.
    fn stale(&mut self, x: &mut Exchange, kind: u16, is_code: bool) -> Option<Outcome> {
        let cache = self.cache.as_mut()?;
        let entry = cache.stale(&self.onward, kind, is_code)?;
        self.settle_server();
        self.socket = None;
        Some(self.give_kept(x, Kept::Stale, *entry))
    }
    /// Have the addresses of the server. False means that they are not here yet.
    fn resolve(&mut self, x: &mut Exchange, net: &Rc<Net>, owner: u64) -> Result<bool, u16> {
        let time = self.settings.resolver_timeout;
        let ways = (&mut self.lookup, &mut self.until, time);
        resolve(&mut self.target, ways, net, owner).map_err(|text| {
            x.log(Level::Error, &text);
            502
        })
    }
    /// Settle what goes out, and what chooses the server, now that variables have the body.
    fn begin(&mut self, x: &mut Exchange) {
        let settings = Rc::clone(&self.settings);
        // The key comes second, since a map in it can change what $1 stands for.
        if self.method.is_empty() {
            self.method = x.upstream_method(&settings, self.target.protocol);
        }
        // What a cache gets serves GET as well.
        let is_http = self.target.protocol == Protocol::Http;
        let converts = is_http && settings.proxy_cache_convert_head;
        if self.cache.is_some() && converts && self.method == b"HEAD" {
            self.method = b"GET".to_vec();
        }
        self.choice.key = x.choice_key(&self.target.group.way);
        self.is_idempotent = !matches!(&self.method[..], b"POST" | b"LOCK" | b"PATCH");
        self.is_repeatable =
            is_repeatable(&self.method) || self.onward.next_upstream & next::NOT_IDEMPOTENT != 0;
        self.is_head = self.method == b"HEAD";
        let has_records = matches!(self.target.protocol, Protocol::FastCgi | Protocol::Grpc);
        let own = settings.proxy_set_body.as_ref().filter(|_| is_http);
        let own = own.map(|body| x.expand(body));
        self.framing = match &own {
            Some(own) => Framing::Length(own.len() as u64),
            None if !self.onward.pass_request_body => Framing::None,
            None => match framing(x.request.body, x.uploaded, x.is_uploaded) {
                Framing::Length(_) | Framing::Chunked if has_records => Framing::Records,
                framing => framing,
            },
        };
        self.size = match (self.framing, x.request.body) {
            (Framing::None, _) => Some(0),
            (Framing::Length(size), _) | (Framing::Records, Length::Bytes(size)) => Some(size),
            _ => None,
        };
        self.own_body = own;
        self.is_streamed = !x.is_uploaded && self.framing != Framing::None;
        self.uses_sendfile =
            settings.sendfile && !self.is_streamed && matches!(self.framing, Framing::Length(_));
        self.first = Instant::now();
    }
    /// Take a connection to the server that was chosen, and put the request into the buffer.
    fn connect(&mut self, x: &mut Exchange, net: &Rc<Net>, owner: u64) -> Result<(), Failure> {
        let settings = Rc::clone(&self.settings);
        let Some(number) = self.number else {
            return Err(Failure::new(next::ERROR, Level::Alert, "no server"));
        };
        let group = Rc::clone(&self.target.group);
        let address = &group.peers[number].address;
        let needs_new = std::mem::take(&mut self.needs_new);
        // The first server gets the request at once.
        self.began = match self.tries {
            0 if !needs_new => self.first,
            _ => Instant::now(),
        };
        self.tries += 1;
        let shown = address.to_string();
        let colon = if shown.starts_with("unix:") { ":" } else { "" };
        x.toward = [
            self.target.scheme(),
            shown.as_bytes(),
            colon.as_bytes(),
            self.shown_uri(),
        ]
        .concat();
        x.attempts.push(Attempt {
            address: shown,
            is_first: std::mem::take(&mut self.is_first),
            ..Attempt::default()
        });
        x.upstream_fields.clear();
        x.upstream_trailer.clear();
        let cache = self.cache.as_ref();
        let size = match self.framing {
            Framing::Length(size) => Some(size),
            _ => None,
        };
        (self.out, self.upgrades) = match self.target.protocol {
            Protocol::Http => {
                x.request_head(&settings, &self.method, &self.target, self.framing, cache)
            }
            Protocol::FastCgi => (x.fastcgi_head(&settings, cache), false),
            Protocol::Uwsgi => match x.uwsgi_head(&settings, cache, size) {
                Ok(head) => (head, false),
                Err(size) => {
                    let text = format!("uwsgi request is too big: {size}");
                    return Err(Failure {
                        status: 500,
                        ..Failure::new(0, Level::Alert, text)
                    });
                }
            },
            Protocol::Scgi => (x.scgi_head(&self.onward, cache, size.unwrap_or(0)), false),
            // That depends on the connection.
            Protocol::Grpc => (Vec::new(), false),
            Protocol::Memcached => ([b"get ", &self.target.uri[..], b"\r\n"].concat(), false),
        };
        self.inside = None;
        if self.target.protocol == Protocol::FastCgi {
            self.inside = Some(Inside::Records(Records::default()));
            if self.framing == Framing::None {
                fastcgi::end_stream(&mut self.out, fastcgi::STDIN);
            }
        }
        (self.gone, self.passed, self.is_cut) = (0, 0, false);
        (self.has_sent, self.has_news) = (false, false);
        self.is_all = matches!(self.framing, Framing::None | Framing::Length(0));
        if let Some(own) = &self.own_body {
            self.out.extend(own);
            self.passed = own.len() as u64;
            self.is_all = true;
        }
        self.input.clear();
        (self.is_kept, self.stage) = (false, Stage::Connect);
        self.until = Some(self.began + self.onward.connect_timeout);
        let wrong = |text| Failure::new(next::ERROR, Level::Error, text);
        let ways = x.ways(&self.onward, &self.target).map_err(wrong)?;
        let kept = match needs_new {
            true => None,
            false => group.kept(number, owner, &ways),
        };
        if let Some((mut socket, use_)) = kept {
            self.begin_stream(x, socket.link.take());
            (self.socket, self.use_, self.is_kept) = (Some(socket), use_, true);
            return Ok(());
        }
        self.begin_stream(x, None);
        let mut start = Start::default();
        if let Some(safety) = &ways.safety {
            // No other server gets the request without the certificate.
            start.identity = safety.identity().map_err(|text| Failure {
                status: 500,
                ..Failure::new(0, Level::Error, text + " while connecting to upstream")
            })?;
            start.slot = group.slot(number, safety, start.identity.as_deref());
        }
        let opened = Socket::open(net, address, &ways, start, owner);
        let socket = opened.map_err(|error| self.not_connected(&error))?;
        self.socket = Some(socket);
        self.use_ = Use {
            since: self.began,
            requests: 0,
        };
        Ok(())
    }
    /// Put the head for a server of HTTP/2 into the buffer, as the connection has it.
    fn begin_stream(&mut self, x: &mut Exchange, link: Option<Box<Link>>) {
        if self.target.protocol != Protocol::Grpc {
            return;
        }
        let mut link = link.unwrap_or_default();
        let fields = x.grpc_head(
            &self.onward,
            &self.method,
            &self.target,
            self.cache.as_ref(),
        );
        let most = self.onward.buffer_size;
        link.begin(&mut self.out, &fields, !self.is_all, most);
        self.inside = Some(Inside::Frames(link));
    }
    fn not_connected(&self, error: &io::Error) -> Failure {
        if let Some(own) = rootless(error) {
            // Another server would not get it from there either.
            return Failure {
                status: 500,
                ..Failure::new(0, own.0, own.1)
            };
        }
        let number = self.number.unwrap_or(0);
        let address = &self.target.group.peers[number].address;
        let (level, text) = not_connected(address, error);
        Failure::new(next::ERROR, level, text)
    }

    /// The server took more of the request, and has time for the next part. Once its answer has
    /// begun, only that counts, except for gRPC, where the request can go on for as long.
    fn took_more(&mut self, now: Instant) {
        (self.has_sent, self.stuck) = (false, None);
        if self.stage != Stage::Relay {
            self.until = Some(now + self.onward.send_timeout);
        }
    }
    /// Send what there is of the request, or so much of it that other connections have their turn.
    /// True means that all of it is out.
    fn push(&mut self, x: &mut Exchange) -> io::Result<bool> {
        let mut left = match (self.uses_sendfile, self.settings.sendfile_max_chunk) {
            (false, _) | (_, 0) => TURN as usize,
            (true, most) => most,
        };
        loop {
            let is_filed = self.gone == self.out.len() && self.has_filed(x);
            let Some(socket) = &mut self.socket else {
                return Ok(true);
            };
            if is_filed {
                if let Some((file, from, to)) = x.upload.filed_part() {
                    if left == 0 {
                        return Ok(false);
                    }
                    let size = usize::try_from(to - from).unwrap_or(usize::MAX);
                    match socket.send_file(file, from, size.min(left)) {
                        Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                        Ok(count) => {
                            left -= count;
                            x.upload.skip(count as u64);
                            self.passed += count as u64;
                            self.is_all = x.upload.len() == 0;
                            self.took_more(Instant::now());
                            note(x, |attempt| attempt.sent += count as u64);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            return Ok(false)
                        }
                        Err(error) if is_missing(&error) => self.uses_sendfile = false,
                        Err(error) => return Err(error),
                    }
                    continue;
                }
            }
            // A small body goes along with the head.
            if self.out.len() - self.gone < PART / 2 && !self.is_all && !self.is_cut {
                // What is out of a long request needs no room any more.
                self.out.drain(..std::mem::take(&mut self.gone));
                // Nobody asks again for a body that the server gets as it comes.
                let is_passed = self.is_streamed && self.stage.has_request();
                let mut body = Vec::new();
                let count = match self.framing {
                    Framing::Records | Framing::Chunked => {
                        let most = match &self.inside {
                            Some(Inside::Frames(link)) => link.room().min(PART),
                            _ => PART,
                        };
                        x.upload.read(&mut body, most)?
                    }
                    _ if is_passed && self.out.is_empty() && x.upload.swap(&mut self.out) => {
                        self.out.len()
                    }
                    _ => x.upload.read(&mut self.out, PART)?,
                };
                self.passed += count as u64;
                self.is_all = x.is_uploaded && x.upload.len() == 0;
                match &mut self.inside {
                    Some(Inside::Frames(link)) => link.send(&mut self.out, &body, self.is_all),
                    Some(Inside::Records(_)) => {
                        fastcgi::stream(&mut self.out, fastcgi::STDIN, &body);
                        if self.is_all {
                            fastcgi::end_stream(&mut self.out, fastcgi::STDIN);
                        }
                    }
                    None if self.framing == Framing::Chunked => {
                        if !body.is_empty() {
                            let size = format!("{:x}\r\n", body.len());
                            self.out.extend([size.as_bytes(), &body, b"\r\n"].concat());
                        }
                        if self.is_all {
                            self.out.extend(b"0\r\n\r\n");
                        }
                    }
                    // memcached gets no body.
                    None | Some(Inside::Item(_)) => (),
                }
                if is_passed && x.upload.len() == 0 {
                    x.is_spent |= x.uploaded > 0;
                    x.upload.forget();
                }
            }
            if self.is_cut || self.gone == self.out.len() {
                self.out.clear();
                self.gone = 0;
                let is_out = socket.flush()? || self.is_cut;
                return Ok(is_out && (self.is_all || self.is_cut));
            }
            // Something waits here in any case, so that the server is watched for room.
            if left == 0 {
                return Ok(false);
            }
            match socket.write(&self.out[self.gone..]) {
                Ok(count) => {
                    left = left.saturating_sub(count);
                    self.gone += count;
                    let now = Instant::now();
                    let since = now - self.began;
                    note(x, |attempt| {
                        attempt.sent += count as u64;
                        attempt.connected.get_or_insert(since);
                    });
                    self.stage = match self.stage {
                        Stage::Connect | Stage::Greet => Stage::Talk,
                        stage => stage,
                    };
                    self.took_more(now);
                    if self.gone == self.out.len() {
                        self.out.clear();
                        self.gone = 0;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) => return Err(error),
            }
        }
    }
    /// Whether the server lets no more of the body come, although there is more.
    fn is_blocked(&self, x: &Exchange) -> bool {
        let is_full = |own: &Inside| matches!(own, Inside::Frames(link) if link.room() == 0);
        !self.is_all && x.upload.len() > 0 && self.inside.as_ref().is_some_and(is_full)
    }
    /// Send the request, and read the head of the answer. Nothing means that it is not here.
    fn talk(&mut self, x: &mut Exchange) -> Result<Option<Head>, Failure> {
        if self.stage == Stage::Connect && !self.is_kept {
            let state = self.socket.as_ref().map(Socket::is_connected);
            if let Some(Err(error)) = state {
                return Err(self.not_connected(&error));
            }
            if self.socket.as_ref().is_some_and(Socket::is_safe) && matches!(state, Some(Ok(true)))
            {
                self.stage = Stage::Greet;
                self.until = Some(Instant::now() + self.onward.connect_timeout);
            }
        }
        if self.stage == Stage::Greet && !self.greet()? {
            return Ok(None);
        }
        let is_sent = match self.push(x) {
            Ok(is_sent) => is_sent,
            Err(error) if self.stage == Stage::Connect && !self.is_kept => {
                return Err(self.not_connected(&error));
            }
            // The answer can be here all the same.
            Err(error) => {
                self.is_cut = true;
                let head = self.read_head(x);
                return match head {
                    Ok(Some(head)) => Ok(Some(head)),
                    Ok(None) if self.socket.is_none() => Ok(None),
                    _ => {
                        let cause = cause(&error);
                        let text =
                            format!("send() failed ({cause}) while sending request to upstream");
                        Err(Failure::new(next::ERROR, Level::Error, text))
                    }
                };
            }
        };
        let now = Instant::now();
        let is_late = |this: &Self| this.until.is_some_and(|until| until <= now);
        if self.stage == Stage::Connect {
            if is_late(self) {
                let text = timed_out() + " while connecting to upstream";
                return Err(Failure::new(next::TIMEOUT, Level::Error, text));
            }
            self.watch(Interest::Write);
            return Ok(None);
        }
        if let Some(head) = self.read_head(x)? {
            return Ok(Some(head));
        }
        if self.socket.is_none() {
            return Ok(None);
        }
        let is_out = self.is_out(x);
        let is_blocked = self.is_blocked(x);
        let is_waiting = !is_sent && is_out && !is_blocked;
        // Time is up for a server that did nothing, and not for one whose client does nothing.
        if is_late(self) && !is_waiting {
            let doing = if is_sent { READS_HEAD } else { SENDS };
            let text = format!("{} while {doing}", timed_out());
            return Err(Failure::new(next::TIMEOUT, Level::Error, text));
        }
        if is_waiting {
            self.until = None;
        } else if is_blocked {
            self.until.get_or_insert(now + self.onward.send_timeout);
        } else if is_sent && !std::mem::replace(&mut self.has_sent, true) {
            self.until = Some(now + self.onward.read_timeout);
        }
        self.watch(match is_sent || is_out {
            true => Interest::Read,
            false => Interest::Both,
        });
        Ok(None)
    }
    /// Whether the next part of the body goes out from its file.
    fn has_filed(&self, x: &Exchange) -> bool {
        let is_plain = self.socket.as_ref().is_some_and(|own| !own.is_safe());
        self.uses_sendfile
            && is_plain
            && !self.is_all
            && !self.is_cut
            && x.upload.filed_part().is_some()
    }
    /// Whether all that is here of the request is out.
    fn is_out(&self, x: &Exchange) -> bool {
        let is_flushed = |socket: &Socket| socket.flush().unwrap_or(true);
        self.gone == self.out.len()
            && !self.has_filed(x)
            && self.socket.as_ref().is_none_or(is_flushed)
    }
    /// Go on with the handshake of TLS. False means that it is not over.
    fn greet(&mut self) -> Result<bool, Failure> {
        let Some(socket) = &mut self.socket else {
            return Ok(true);
        };
        match socket.greet() {
            Ok(true) => return Ok(true),
            Ok(false) => (),
            Err(text) => return Err(Failure::new(next::ERROR, Level::Error, text + HANDSHAKE)),
        }
        if self.until.is_some_and(|until| until <= Instant::now()) {
            let text = timed_out() + HANDSHAKE;
            return Err(Failure::new(next::TIMEOUT, Level::Error, text));
        }
        let is_flushed = socket.flush().unwrap_or(true);
        self.watch(match is_flushed {
            true => Interest::Read,
            false => Interest::Both,
        });
        Ok(false)
    }
    fn watch(&mut self, interest: Interest) {
        if let Some(socket) = &mut self.socket {
            let _ = socket.watch(interest);
        }
    }
    fn read_head(&mut self, x: &mut Exchange) -> Result<Option<Head>, Failure> {
        let most = self.onward.buffer_size;
        let wrong = |text: String| {
            let text = format!("{text} while {READS_HEAD}");
            Failure::new(next::INVALID, Level::Error, text)
        };
        let caught = "FastCGI sent what fastcgi_catch_stderr names in stderr";
        // Where in the answer the application said such a thing.
        let mut caught_at = None;
        loop {
            if let Some(Inside::Frames(link)) = &mut self.inside {
                if let Some((mut head, size)) = link.take_head() {
                    self.head = size;
                    let has_none = self.is_head || matches!(head.status, 204 | 304);
                    if link.has_only_head() && !has_none {
                        head.length = Some(0);
                    }
                    return Ok(Some(head));
                }
                if link.is_refused() && self.is_kept && !x.is_spent {
                    return Ok(self.connect_again(x));
                }
            } else if !self.input.is_empty() {
                let head = match self.target.protocol {
                    Protocol::Http | Protocol::Grpc => Head::read(&self.input),
                    Protocol::Memcached => {
                        let line = &self.input[..self.input.len().min(most)];
                        Head::of_item(line, &self.target.uri, &self.settings)
                    }
                    protocol => Head::of_cgi(&self.input, protocol != Protocol::FastCgi),
                };
                match head.map_err(wrong)? {
                    // Behind the head it is too late for another answer.
                    Some((_, size)) if caught_at.is_some_and(|at| at < size) => {
                        return Err(wrong(caught.into()));
                    }
                    Some((_, size)) if size > most => {
                        return Err(wrong("upstream sent too big header".into()));
                    }
                    Some((head, size)) => {
                        self.input.drain(..size);
                        // A record of FastCGI has a head of its own.
                        let is_in_record = self.target.protocol == Protocol::FastCgi;
                        self.head = size as u64 + if is_in_record { 8 } else { 0 };
                        // An interim answer says nothing that this side could not know.
                        if head.status >= 200 || head.status == 101 {
                            return Ok(Some(head));
                        }
                        continue;
                    }
                    None if self.input.len() >= most => {
                        return Err(wrong("upstream sent too big header".into()));
                    }
                    None => (),
                }
            }
            if caught_at.is_some() {
                return Err(wrong(caught.into()));
            }
            if let Some(text) = self.inside.as_ref().and_then(Inside::no_head) {
                return Err(wrong(text));
            }
            if self.has_turn_over() {
                self.until = Some(Instant::now() + self.onward.read_timeout);
                return Ok(None);
            }
            let Some(socket) = &mut self.socket else {
                return Ok(None);
            };
            let room = match &mut self.inside {
                Some(inside) => inside.end(),
                None => &mut self.input,
            };
            have_buffer(&self.net, room);
            let result = socket.read(room, PART);
            let count = *result.as_ref().unwrap_or(&0);
            note(x, |attempt| attempt.received += count as u64);
            let is_first = x
                .attempts
                .last()
                .is_some_and(|own| own.received == count as u64);
            let is_unused = self.is_kept && is_first && self.is_repeatable && !self.is_streamed;
            match result {
                Ok(0) if is_unused => return Ok(self.connect_again(x)),
                Ok(0) => {
                    let text = "upstream prematurely closed connection";
                    let text = format!("{text} while {READS_HEAD}");
                    return Err(Failure::new(next::ERROR, Level::Error, text));
                }
                Ok(_) => {
                    self.turn.1 += count;
                    let errors = self.take_records(x, READS_HEAD);
                    let list = &self.settings.fastcgi_catch_stderr;
                    let is_caught = |(_, text): &&(usize, Vec<u8>)| {
                        let has = |own: &Vec<u8>| text.windows(own.len()).any(|part| part == own);
                        list.iter().any(|own| !own.is_empty() && has(own))
                    };
                    caught_at = errors.iter().find(is_caught).map(|(at, _)| *at);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if self.turn.1 > 0 {
                        self.until = Some(Instant::now() + self.onward.read_timeout);
                    }
                    return Ok(None);
                }
                Err(_) if is_unused => return Ok(self.connect_again(x)),
                Err(error) => {
                    let text = format!("recv() failed ({}) while {READS_HEAD}", trouble(&error));
                    return Err(Failure::new(next::ERROR, Level::Error, text));
                }
            }
        }
    }
    /// Whether others have their turn. Of what a server sends, much can be for nobody, such as
    /// interim heads, so that no buffer fills up, and small parts for the client can be in between.
    fn has_turn_over(&mut self) -> bool {
        let turn = self.net.as_ref().map_or(0, |net| net.turn.get());
        if self.turn.0 != turn {
            self.turn = (turn, 0);
        }
        self.turn.1 as u64 >= TURN
    }
    /// Take what came of records or frames apart, and log what an application says of errors.
    fn take_records(&mut self, x: &mut Exchange, doing: &str) -> Vec<(usize, Vec<u8>)> {
        let errors = match &mut self.inside {
            Some(Inside::Records(records)) => records.take(&mut self.input),
            Some(Inside::Frames(link)) => {
                let was_full = link.room() == 0;
                let size = self.out.len();
                link.take(&mut self.input, &mut self.out);
                self.has_news |= self.out.len() > size || was_full && link.room() > 0;
                if link.is_over() {
                    x.upstream_trailer.append(&mut link.trailer);
                }
                return Vec::new();
            }
            Some(Inside::Item(item)) => {
                item.take(&mut self.input);
                return Vec::new();
            }
            None => return Vec::new(),
        };
        for (_, text) in &errors {
            let text = shown(text.trim_ascii_end());
            let text = format!("FastCGI sent in stderr: \"{text}\" while {doing}");
            x.log(Level::Error, &text);
        }
        errors
    }
    /// The server closed a connection that was kept while the request was on its way there. That
    /// is no failure of the server, and the same one gets the request once more, on a new connection.
    fn connect_again(&mut self, x: &mut Exchange) -> Option<Head> {
        self.is_first = x.attempts.pop().is_some_and(|attempt| attempt.is_first);
        x.upload.rewind();
        self.tries -= 1;
        self.needs_new = true;
        (self.socket, self.stage) = (None, Stage::Connect);
        None
    }

    /// End an attempt that failed. Nothing means that another server has the request now.
    fn fail(&mut self, x: &mut Exchange, failure: Failure) -> Option<Outcome> {
        x.log(failure.level, &failure.text);
        note(x, |attempt| attempt.status = Some(failure.status));
        let doing = failure.text.rfind(" while ").map(|at| &failure.text[at..]);
        match self.turn_to_next(
            x,
            failure.kind,
            failure.kind != 0,
            doing.unwrap_or_default(),
        ) {
            true => None,
            false => {
                let stale = self.stale(x, failure.kind, false);
                Some(stale.unwrap_or(Outcome::Status(failure.status)))
            }
        }
    }
    /// Give the request to the next server, if there is one and the configuration lets it.
    fn turn_to_next(&mut self, x: &mut Exchange, kind: u16, is_bad: bool, doing: &str) -> bool {
        let group = Rc::clone(&self.target.group);
        let is_sent = self.stage.has_request();
        let may_go_on = self.onward.next_upstream & kind != 0
            && (self.is_idempotent
                || !is_sent
                || self.onward.next_upstream & next::NOT_IDEMPOTENT != 0)
            && (!self.is_streamed || !is_sent)
            && (self.onward.next_upstream_tries == 0
                || self.tries < self.onward.next_upstream_tries)
            && (self.onward.next_upstream_timeout.is_zero()
                || self.first.elapsed() < self.onward.next_upstream_timeout);
        let other = match may_go_on {
            true => group.pick(&mut self.choice),
            false => None,
        };
        // An answer that is passed on has its server still.
        if other.is_none() && kind >= next::CODES[0].1 {
            return false;
        }
        if let Some(number) = self.number.take() {
            if group.leave(number, is_bad) {
                let text = format!("upstream server temporarily disabled{doing}");
                x.log(Level::Warn, &text);
            }
        }
        let since = self.began.elapsed();
        note(x, |attempt| attempt.ended = Some(since));
        (self.socket, self.number) = (None, other);
        if other.is_some() {
            x.upload.rewind();
            self.stage = Stage::Connect;
        }
        other.is_some()
    }

    /// Decide what becomes of an answer whose head is here. Nothing means that another server
    /// is asked.
    fn judge(&mut self, x: &mut Exchange, head: Head) -> Option<Outcome> {
        let settings = Rc::clone(&self.settings);
        let since = self.began.elapsed();
        let doing = format!(" while {READS_HEAD}");
        for text in &head.again {
            x.log(Level::Warn, &(text.clone() + &doing));
        }
        note(x, |attempt| {
            attempt.status = Some(head.status);
            attempt.answered = Some(since);
        });
        let is_memcached = self.target.protocol == Protocol::Memcached;
        if is_memcached && head.status == 404 {
            let key = shown(&self.target.uri);
            let text = format!("key: \"{key}\" was not found by memcached{doing}");
            x.log(Level::Info, &text);
            // That was all of the answer, and the connection serves another request.
            (self.frames, self.may_keep) = (Intake::new(Length::Nothing), true);
            self.unframe(x);
        }
        let kind = next::CODES.iter().find(|(code, _)| *code == head.status);
        if let Some((code, kind)) = kind {
            // The documentation takes these two for good answers in any case.
            let is_bad = !matches!(code, 403 | 404);
            if self.onward.next_upstream & kind != 0 && self.turn_to_next(x, *kind, is_bad, &doing)
            {
                return None;
            }
            if let Some(outcome) = self.stale(x, *kind, true) {
                return Some(outcome);
            }
        }
        self.until = None;
        if let Some(cache) = &mut self.cache {
            if let Some(entry) = cache.renewed(x, &self.onward, &head) {
                self.frames = Intake::new(Length::Nothing);
                self.may_keep = match self.inside {
                    Some(_) => settings.fastcgi_keep_conn,
                    None => !head.closes,
                };
                self.unframe(x);
                self.settle_server();
                self.socket = None;
                return Some(self.give_kept(x, Kept::Revalidated, *entry));
            }
        }
        let mut reply = match self.dress(x, &head) {
            Ok(reply) => reply,
            Err(outcome) => return Some(outcome),
        };
        if head.status == 101 {
            let fields = head.fields.iter();
            let chosen = protocols(fields.map(|(name, value)| (&name[..], &value[..])));
            let is_asked = is_among(&chosen, &protocols(x.request.fields()));
            if x.request.version != 11 || !is_asked || !self.upgrades {
                let text = "upstream switched to a protocol that nobody asked for";
                x.log(Level::Error, &(text.to_owned() + &doing));
                return Some(Outcome::Status(502));
            }
            self.stage = Stage::Tunnel;
            return Some(Outcome::Reply(reply));
        }
        self.stage = Stage::Relay;
        reply.body.is_open = true;
        reply.may_have_trailer =
            matches!(&self.inside, Some(Inside::Frames(link)) if !link.has_only_head());
        let has_none = self.is_head || matches!(head.status, 204 | 304);
        if self.is_head && !x.is_head() && !matches!(head.status, 204 | 304) {
            // proxy_method leaves nothing of the body that the length is about.
            (reply.length, reply.has_ranges) = (Some(0), false);
        }
        self.frames = match (head.is_chunked, head.length) {
            _ if has_none => Intake::new(Length::Nothing),
            (true, _) => Intake::new(Length::Chunked),
            (false, Some(length)) => Intake::new(Length::Bytes(length)),
            (false, None) => Intake::endless(),
        };
        self.ends_with_it = !has_none && !head.is_chunked && head.length.is_none();
        self.may_keep = !head.closes && !self.ends_with_it;
        if is_memcached && self.is_head {
            // The bytes come all the same, and nobody waits for them.
            self.may_keep = false;
        } else if is_memcached {
            let mut item = Item::new(head.length.unwrap_or(0), std::mem::take(&mut self.input));
            item.take(&mut self.input);
            self.inside = Some(Inside::Item(item));
        }
        if let Some(inside) = &self.inside {
            let keeps = !matches!(inside, Inside::Records(_)) || settings.fastcgi_keep_conn;
            (self.ends_with_it, self.may_keep) = (false, keeps);
        }
        if let Some(cache) = self.cache.as_mut().filter(|_| self.is_buffered) {
            cache.begin(x, &self.onward, &head);
        }
        if self.is_buffered && !self.is_head {
            self.saving = Saving::new(x, &self.onward, &head);
        }
        if !self.unframe(x) {
            self.break_off(x, BAD_CHUNKS);
        }
        if self.stage == Stage::Relay {
            self.until = Some(Instant::now() + self.onward.read_timeout);
        }
        Some(match (self.cache.is_some(), x.have_slices(reply)) {
            // The server did not see the conditions of the client.
            (true, Outcome::Reply(reply)) => weigh(x, &settings, reply),
            (_, outcome) => outcome,
        })
    }
    /// Turn the head of an answer into what the client gets, unless the configuration has
    /// something else for it.
    fn dress(&mut self, x: &mut Exchange, head: &Head) -> Result<Reply, Outcome> {
        let settings = Rc::clone(&self.settings);
        let is_memcached = self.target.protocol == Protocol::Memcached;
        if is_memcached && head.status == 404 {
            return Err(Outcome::Status(404));
        }
        if !is_memcached {
            x.upstream_fields.clone_from(&head.fields);
        }
        let has_own_page = self.onward.intercept_errors
            && head.status >= 300
            && settings
                .error_page
                .iter()
                .any(|page| page.codes.contains(&head.status));
        if has_own_page && x.may_fail() {
            if head.status == 401 {
                let asks =
                    |(name, _): &&(Vec<u8>, _)| name.eq_ignore_ascii_case(b"www-authenticate");
                x.carried.extend(head.fields.iter().filter(asks).cloned());
            }
            self.settle_server();
            x.upstream_trailer.clear();
            return Err(Outcome::Status(head.status));
        }
        let accel = |name: &str, bit: u16| {
            let is_ignored = self.onward.ignore_headers & bit != 0;
            head.field(name)
                .filter(|value| !is_ignored && !value.is_empty())
        };
        use crate::proxy::ignored;
        if let Some(rate) = accel("x-accel-limit-rate", ignored::LIMIT_RATE) {
            x.rate = units::size(rate).or(x.rate);
        }
        match accel("x-accel-buffering", ignored::BUFFERING) {
            Some(word) if word.eq_ignore_ascii_case(b"no") => self.is_buffered = false,
            Some(word) if word.eq_ignore_ascii_case(b"yes") => self.is_buffered = true,
            _ => (),
        }
        if let Some(to) = accel("x-accel-redirect", ignored::REDIRECT) {
            for (name, value) in &head.fields {
                let is_kept = [
                    "Set-Cookie",
                    "Content-Disposition",
                    "Cache-Control",
                    "Accept-Ranges",
                    "Expires",
                ]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known.as_bytes()));
                if is_kept {
                    x.carried.push((name.clone(), value.clone()));
                } else if name.eq_ignore_ascii_case(b"content-type") {
                    x.kind = Some(value.clone());
                }
            }
            self.settle_server();
            x.upstream_trailer.clear();
            return Err(x.go_encoded(to));
        }
        let mut reply = x.reply_of(head, &self.pass, &settings);
        if let Some(charset) = accel("x-accel-charset", ignored::CHARSET) {
            x.charset = Some(charset.into());
        }
        // The server did not hear of the range where a cache gets all of the answer, or where
        // something else here needed it. It may not say then that it has ranges.
        let unit = head.field("accept-ranges");
        let has_bytes = unit.map(|unit| unit.eq_ignore_ascii_case(b"bytes"));
        let is_ours = match self.cache.is_some() || self.stage == Stage::Over {
            true => has_bytes == Some(true),
            false => has_bytes != Some(false) && x.kept_range(&self.onward),
        };
        if let Some(theirs) = reply.theirs.as_mut().filter(|_| is_ours) {
            // This server says so itself.
            theirs.remove("accept-ranges");
        }
        if is_memcached {
            reply.kind = content::kind(x);
        }
        reply.has_ranges = (self.onward.force_ranges || is_ours || is_memcached)
            && head.status == 200
            && head.length.is_some();
        Ok(reply)
    }
    /// The server did its part, whatever becomes of the answer.
    fn settle_server(&mut self) {
        if let Some(number) = self.number.take() {
            self.target.group.leave(number, false);
        }
    }

    /// Take the body out of what came. False means that its chunks do not hold.
    fn unframe(&mut self, x: &mut Exchange) -> bool {
        let is_plain = self
            .frames
            .left()
            .is_some_and(|left| self.input.len() as u64 <= left);
        let start = self.spool.held();
        let result = if is_plain && start == 0 {
            self.frames.skip(self.input.len() as u64);
            std::mem::swap(&mut self.input, self.spool.end());
            Ok(())
        } else {
            self.frames.pass(&mut self.input, Some(self.spool.end()))
        };
        self.keep_part(x, start);
        let size = self.frames.size;
        // Of an application the records count, except for what is about a body that is not there.
        let head = self.inside.is_some().then_some(match self.is_head {
            true => u64::MAX,
            false => self.head,
        });
        note(x, |attempt| {
            attempt.length = head.map_or(size, |head| attempt.received.saturating_sub(head));
        });
        if self.frames.is_done() {
            if !self.input.is_empty() {
                self.may_keep = false;
            }
            let has_more = !std::mem::take(&mut self.input).is_empty();
            if has_more && !self.is_head && !std::mem::replace(&mut self.has_surplus, true) {
                let text = "upstream sent more data than specified in \"Content-Length\" header \
                            while reading upstream";
                x.log(Level::Warn, text);
            }
        }
        let Some(inside) = &self.inside else {
            if self.frames.is_done() {
                self.finish(x, Stage::Over);
            }
            return result.is_ok();
        };
        if matches!(inside, Inside::Item(item) if item.is_wrong()) {
            let text = "memcached sent invalid trailer while reading upstream";
            x.log(Level::Error, text);
        }
        // Whatever size the head has, the server says itself that the request is over.
        let needs_more = !self.frames.is_done() && self.frames.left() != Some(u64::MAX);
        match inside.fault().map(str::to_owned) {
            Some(text) => self.break_off(x, &text),
            None if inside.has_all() && needs_more => {
                self.break_off(x, inside.too_short());
            }
            None if inside.is_over() => self.finish(x, Stage::Over),
            None => (),
        }
        result.is_ok()
    }
    /// The answer is over, one way or the other.
    fn finish(&mut self, x: &mut Exchange, stage: Stage) {
        if std::mem::take(&mut self.has_news) && self.is_all && stage == Stage::Over {
            // The next request on the connection waits for no answer to a ping.
            self.may_keep &= self.push(x).is_ok();
        }
        let since = self.began.elapsed();
        note(x, |attempt| attempt.ended = Some(since));
        (self.stage, self.until, self.is_paused) = (stage, None, false);
        self.stuck = None;
        self.end_keeping(x, stage == Stage::Over);
        let socket = self.socket.take();
        let Some(number) = self.number.take() else {
            return;
        };
        self.target.group.leave(number, stage == Stage::Broken);
        // What is missing of a body, or too much, would count as a part of the next request.
        let is_right = self.size.is_none_or(|size| size == self.passed);
        let is_all_out = is_right && self.is_all && !self.is_cut && self.gone == self.out.len();
        self.may_keep &= self.inside.as_ref().is_none_or(Inside::is_free);
        let is_out = |socket: &Socket| is_all_out && socket.flush().unwrap_or(false);
        if let Some(mut socket) = socket.filter(|own| self.may_keep && is_out(own)) {
            if let Some(Inside::Frames(mut link)) = self.inside.take() {
                if let Some(net) = &self.net {
                    net.give_back(std::mem::take(link.end()));
                }
                socket.link = Some(link);
            }
            let use_ = Use {
                requests: self.use_.requests + 1,
                ..self.use_
            };
            if stage == Stage::Over {
                self.target.group.keep(number, socket, use_);
            }
        }
    }
    /// The server says no more. An item of memcached that is all here lacks only the words behind
    /// it, and the client has nothing to miss.
    fn hear_no_more(&mut self, x: &mut Exchange, text: &str) {
        if matches!(&self.inside, Some(Inside::Item(item)) if item.has_all()) {
            x.log(Level::Error, &format!("{text} while reading upstream"));
            return self.finish(x, Stage::Over);
        }
        self.break_off(x, text);
    }
    fn break_off(&mut self, x: &mut Exchange, text: &str) {
        self.break_off_while(x, text, "reading upstream");
    }
    fn break_off_while(&mut self, x: &mut Exchange, text: &str, doing: &str) {
        x.log(Level::Error, &format!("{text} while {doing}"));
        self.finish(x, Stage::Broken);
    }

    /// Read what the server has, up to so many bytes in memory.
    fn read_on(&mut self, x: &mut Exchange, most: usize) {
        if self.stage != Stage::Relay {
            return;
        }
        // The rest of a request whose answer came early.
        if !(self.is_all && self.out.is_empty() || self.is_cut) && self.push(x).is_err() {
            (self.is_cut, self.may_keep) = (true, false);
        }
        while self.stage == Stage::Relay && self.spool.held() < most {
            // All of a plain body is for the client, and fills the buffer.
            if self.has_turn_over() && self.inside.is_some() {
                return self.wait_for_more(x);
            }
            let mut part = (most - self.spool.held()).min(PART);
            if self.rate != 0 {
                let got = self.frames.size;
                let allowed = self.rate.saturating_mul(self.began.elapsed().as_secs() + 1);
                if got >= allowed {
                    let next = Duration::from_secs(got / self.rate);
                    let pause = (self.began + next).max(Instant::now() + Duration::from_millis(10));
                    (self.until, self.is_paused) = (Some(pause), true);
                    self.stuck = None;
                    return self.watch(Interest::Nothing);
                }
                part = part.min((allowed - got) as usize);
            }
            // Where the end of the output came, only that of the request is missing.
            let is_item = matches!(self.inside, Some(Inside::Item(_)));
            let has_all = !is_item && self.inside.as_ref().is_some_and(Inside::has_all);
            let Some(socket) = &mut self.socket else {
                return;
            };
            // Without chunks the bytes go right to their place.
            let left = self.frames.left().filter(|_| self.inside.is_none());
            let room = match (&mut self.inside, left) {
                (Some(inside), _) => inside.end(),
                (None, Some(_)) => self.spool.end(),
                (None, None) => &mut self.input,
            };
            let start = room.len();
            // One more byte than there should be tells of a server that sends too much.
            let part = left.map_or(part, |left| {
                part.min(
                    usize::try_from(left)
                        .unwrap_or(usize::MAX)
                        .saturating_add(1),
                )
            });
            have_buffer(&self.net, room);
            let result = socket.read(room, part);
            let count = *result.as_ref().unwrap_or(&0);
            note(x, |attempt| attempt.received += count as u64);
            match result {
                Ok(0) if self.ends_with_it => {
                    // Someone in between can have cut it, which would then last in a cache.
                    if socket.is_cut() {
                        self.end_keeping(x, false);
                    }
                    self.finish(x, Stage::Over);
                }
                Ok(0) if has_all => self.finish(x, Stage::Over),
                Ok(0) => self.hear_no_more(x, "upstream prematurely closed connection"),
                Ok(count) => {
                    self.turn.1 += count;
                    self.until = None;
                    if let Some(left) = left {
                        let own = (count as u64).min(left);
                        room.truncate(start + own as usize);
                        self.keep_part(x, start);
                        self.frames.skip(own);
                        self.input.resize(count - own as usize, 0);
                    }
                    self.take_records(x, "reading upstream");
                    if self.stuck.is_some() && self.is_out(x) {
                        // It can have its reasons to give no more room, and is not silent.
                        self.stuck = None;
                    }
                    if !self.unframe(x) {
                        self.break_off(x, BAD_CHUNKS);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::mem::take(&mut self.has_news) && self.push(x).is_err() {
                        (self.is_cut, self.may_keep) = (true, false);
                    }
                    let now = Instant::now();
                    let until = self.until.filter(|_| !self.is_paused);
                    if until.is_some_and(|until| until <= now) {
                        return self.hear_no_more(x, &timed_out());
                    }
                    (self.is_paused, self.until) = (false, until);
                    self.wait_for_more(x);
                    if self.stuck.is_some_and(|until| until <= now) {
                        self.break_off_while(x, &timed_out(), SENDS);
                    }
                    return;
                }
                Err(error) => {
                    let text = format!("recv() failed ({})", trouble(&error));
                    self.hear_no_more(x, &text);
                }
            }
        }
        if self.stage == Stage::Relay {
            // It waits for the client, and so may the server, before it takes more.
            (self.until, self.stuck, self.is_paused) = (None, None, false);
        }
    }
    /// Have the server go on, and give it time for that.
    fn wait_for_more(&mut self, x: &Exchange) {
        let next = Instant::now() + self.onward.read_timeout;
        self.until.get_or_insert(next);
        let is_out = self.is_cut || self.is_out(x);
        let is_grpc = matches!(self.inside, Some(Inside::Frames(_)));
        if is_grpc && !self.is_cut && (!is_out || self.is_blocked(x)) {
            let next = Instant::now() + self.onward.send_timeout;
            self.stuck.get_or_insert(next);
        } else {
            self.stuck = None;
        }
        self.watch(match is_out {
            true => Interest::Read,
            false => Interest::Both,
        });
    }
    /// How much of the answer is in memory at most.
    fn most(&self) -> usize {
        let (count, size) = self.onward.buffers;
        let first = self.onward.buffer_size.max(1024);
        match self.is_buffered {
            true => count.saturating_mul(size).saturating_add(first).max(PART),
            false => first,
        }
    }
    fn pull(&mut self, x: &mut Exchange) -> Pulled {
        self.spool.forget();
        // Many small parts would cost more than they are worth.
        let least = match self.is_buffered {
            true => x.settings().postpone_output as u64,
            false => 0,
        };
        let room = self.most().min(PART.max(least as usize));
        if self.spool.len() == 0 || self.spool.len() < least {
            self.read_on(x, room);
        }
        match self.stage {
            // Where no more fits into memory, what is there has to go out first.
            Stage::Relay if self.spool.len() < least && self.spool.held() < room => Pulled::Dry,
            _ if self.spool.len() > 0 => Pulled::Some,
            Stage::Broken => Pulled::Broken,
            Stage::Relay => Pulled::Dry,
            _ => Pulled::End,
        }
    }
    fn absorb(&mut self, x: &mut Exchange) {
        let start = self.frames.size;
        loop {
            self.read_on(x, self.most());
            if self.stage != Stage::Relay || self.spool.held() < self.most() {
                return;
            }
            if self.frames.size - start >= TURN {
                // There is more, and other connections have their turn.
                return self.watch(Interest::Read);
            }
            if let Some((file, size)) = self.whole(x) {
                if self.spool.leave_to(&file, size).is_ok() {
                    continue;
                }
            }
            // The file of a cache has it anyway, unless the cache just gave it up.
            let largest = match self.is_storing() {
                true => u64::MAX,
                false => self.onward.max_temp_file_size,
            };
            // A part of what is in memory may still fit into the file.
            if !self.is_buffered || self.spool.filed() >= largest {
                return self.watch(Interest::Nothing);
            }
            let folder = &self.onward.temp_path.0;
            match self.spool.spill(folder, largest) {
                Ok(Some(path)) => {
                    let text = "an upstream response is buffered to a temporary file";
                    let text = format!("{text} {} while reading upstream", shown(&path));
                    x.log(Level::Warn, &text);
                }
                Ok(None) => (),
                Err(error) => {
                    x.log(Level::Crit, &failure("open()", folder, &error));
                    self.is_buffered = false;
                    return self.watch(Interest::Nothing);
                }
            }
        }
    }

    // The tunnel.
    pub fn tunnel_socket(&mut self) -> Option<&mut Socket> {
        self.socket.as_mut()
    }
    pub fn tunnel_time(&self) -> Duration {
        self.onward.read_timeout
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        if let Some(net) = &self.net {
            net.give_back(std::mem::take(&mut self.input));
            if let Some(inside) = &mut self.inside {
                net.give_back(std::mem::take(inside.end()));
            }
            net.give_back(std::mem::take(self.spool.end()));
        }
        if let Some(number) = self.number {
            self.target.group.forget(number);
        }
    }
}
