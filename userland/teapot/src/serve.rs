//! From a request to an answer: the steps of ngx_http_rewrite_module, the choice of a
//! location, who may have the answer, and which file it is.
use crate::{
    access,
    cache::Claim,
    caching::Kept,
    client,
    conf::*,
    content,
    dav::{self, Work},
    inner::Beside,
    limits::{Hold, Verdict},
    listen::Address,
    log::{failure, report, shown, Clock, LogFile},
    opened::{self, Facts},
    pages,
    proxied::Origin,
    proxy::Theirs,
    reads::{Ahead, Crews, Reader},
    relay::{Attempt, Relay},
    request::{decode, encode, Escaped, Length, Request},
    room::Place,
    session::Talk,
    slice::{Slice, Slices},
    spool::Spool,
    ssi::Shared,
    tally::Doing,
    userid::Ids,
    value::{Part, Value, Var},
    vars::ROOT,
    whole::{Stop, Whole},
};
use bu_tls::server::Agreed;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    fs::File,
    io,
    net::SocketAddr,
    path::Path,
    rc::Rc,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

/// What a request needs to know of its connection.
#[derive(Clone)]
pub struct Link {
    pub number: u64,
    /// Over QUIC a client can move.
    pub peer: Cell<Option<SocketAddr>>,
    pub local: Option<SocketAddr>,
    /// Where the server listens.
    pub address: Address,
    pub started: Instant,
    pub requests: Cell<usize>,
    /// Whether the request came along with the one before it.
    pub pipelined: Cell<bool>,
    /// What the worker counts the connection as.
    pub doing: Cell<Doing>,
    /// How many of its requests go on without the client.
    pub left: Cell<usize>,
    /// Whose connection it stands for, by the PROXY protocol.
    pub origin: OnceCell<Box<Origin>>,
    /// What counts for it at a listener that passed it on, as long as it is there.
    pub held: RefCell<Vec<Rc<Hold>>>,
    /// Whether requests are of HTTP/0.9 over QUIC.
    pub is_plain: Cell<bool>,
    /// What came of the handshake, with TLS.
    pub agreed: OnceCell<Agreed>,
    /// The same of a handshake with another listener, which passed the client on. The rules of this
    /// one have to hold for it before it counts here.
    pub elsewhere: Option<Agreed>,
    /// Whether requests of the client count already, though the handshake is not over.
    pub is_early: Cell<bool>,
    /// What its events have, and the threads that read files for it.
    pub token: Cell<u64>,
    pub crews: Rc<Crews>,
    /// Whether one of its requests has a change of files that waits for a thread.
    pub has_change: Arc<AtomicBool>,
    /// Whether debug_connection names the client.
    pub is_debugged: bool,
}
impl Link {
    /// Who the client is, and where it came to, for a message without a request.
    pub fn whom(&self) -> String {
        format!(", client: {}, server: {}", self.client(), self.address)
    }
    /// The logs for messages about this connection.
    pub fn logs<'a>(&self, logs: &'a [(LogFile, Level)]) -> Cow<'a, [(LogFile, Level)]> {
        match self.is_debugged {
            true => logs.iter().map(|(file, _)| (*file, Level::Debug)).collect(),
            false => logs.into(),
        }
    }
    pub fn has_tls(&self) -> bool {
        self.agreed.get().is_some()
    }
    pub fn scheme(&self) -> &'static [u8] {
        match self.has_tls() {
            true => b"https",
            false => b"http",
        }
    }
    /// The address of the client, as the logs show it.
    pub fn client(&self) -> String {
        match self.peer.get() {
            Some(peer) => peer.ip().to_canonical().to_string(),
            None => "unix:".into(),
        }
    }
}

/// What goes out behind the head.
pub enum Piece {
    Bytes(Vec<u8>),
    /// A part of the file, from one offset to another.
    File(u64, u64),
}
impl Piece {
    pub fn size(&self) -> u64 {
        match self {
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::File(start, end) => end - start,
        }
    }
}
#[derive(Default)]
pub struct Body {
    pub file: Option<Arc<File>>,
    /// The size of its blocks, where it is read past the memory of the system.
    pub align: usize,
    pub pieces: VecDeque<Piece>,
    /// The threads that read it, and what they have.
    pub reader: Option<Reader>,
    pub ahead: Option<Ahead>,

    /// Whether more of it comes from another server.
    pub is_open: bool,
    /// The only part of that which the client gets: how much is ahead of it, and its size.
    pub window: Option<(u64, u64)>,
    /// All of it, where it comes in slices.
    pub slices: Option<Box<Slices>>,
    /// The memory for pictures that it takes until the client has it.
    pub place: Option<Place>,
}
impl Body {
    pub fn text(text: Vec<u8>) -> Self {
        Self {
            pieces: [Piece::Bytes(text)].into(),
            ..Self::default()
        }
    }
}

/// An answer, before the fields and filters of the configuration.
#[derive(Default)]
pub struct Reply {
    pub status: u16,
    pub kind: Option<Vec<u8>>,
    pub length: Option<u64>,
    pub modified: Option<i64>,
    pub etag: Option<String>,
    /// Whether the body is packed already.
    pub is_packed: bool,
    /// Whether a part of the body may go out alone.
    pub has_ranges: bool,
    /// Whether the connection ends without any answer.
    pub is_silent: bool,
    pub body: Body,
    /// Whether another server can send fields behind the body.
    pub may_have_trailer: bool,
    /// The words and the fields of the server that it came from.
    pub theirs: Option<Theirs>,
}
impl Reply {
    pub fn text(status: u16, kind: Option<Vec<u8>>, text: Vec<u8>) -> Self {
        Self {
            status,
            kind,
            length: Some(text.len() as u64),
            body: Body::text(text),
            ..Self::default()
        }
    }
}

/// What comes of a step.
pub enum Outcome {
    Reply(Reply),
    /// The answer for a code, by way of error_page.
    Status(u16),
    /// Begin again with another URI and other arguments.
    Uri(Vec<u8>, Option<Vec<u8>>),
    Named(Vec<u8>),
    /// Go on in the same place after this time.
    Wait(Duration),
    /// Go on once another server answers.
    Upstream,
}
/// Why there is no answer yet.
pub enum Pending {
    Time(Duration),
    Upstream,
}
/// How the steps of a block end.
enum Flow {
    On,
    Stop,
    Leave(Outcome),
}

/// What a location says of a client.
enum Entry {
    Open,
    /// auth_request has the last word: its URI, and the code that it can lift.
    Ask(Rc<Vec<u8>>, Option<u16>),
    Closed(u16),
}

/// Where a client is sent.
pub struct Location {
    pub to: Vec<u8>,
    /// Whether the head names this server in front of it.
    pub is_here: bool,
}

/// One request and its answer.
pub struct Exchange {
    pub config: Rc<Config>,
    pub clock: Rc<Clock>,
    pub link: Rc<Link>,
    /// Which of the requests of its connection it is.
    pub number: usize,
    /// The client, if a server that is trusted names another one than itself.
    pub real: Option<client::Real>,
    pub request: Rc<Request>,
    pub server: usize,
    pub node: usize,
    pub method: Vec<u8>,
    /// The present URI, which a step can change.
    pub path: Vec<u8>,
    pub args: Option<Vec<u8>>,
    pub own: Vec<Option<Vec<u8>>>,
    pub groups: Option<Box<(Vec<u8>, bu_pcre::Captures)>>,
    pub started: Instant,
    pub status: u16,
    /// The code that an error page has in place of its own.
    over: Option<u16>,
    /// Whether an error page is on its way.
    has_failed: bool,
    /// Whether `rewrite ... break` made the URI, which counts as it is then.
    pub is_rewritten: bool,
    /// Whether the URI is no longer the one of the client.
    is_internal: bool,
    /// Whether this server made the request, beside the one of a client.
    pub is_inner: bool,
    /// The method that the one of the client had then, for the variable.
    pub asked_method: Vec<u8>,
    /// Whether its answer goes into the body of that one.
    pub is_part: bool,
    /// How many pages it is within.
    pub depth: usize,
    /// What the pages of the answer share, once they have something.
    pub pages: Option<Box<Shared>>,
    /// Whether it goes on for a cache only.
    pub is_alone: bool,
    /// Whether it gets a new answer for a cache while a client has the old one.
    pub is_update: bool,
    /// The requests beside this one.
    pub beside: Option<Box<Beside>>,
    /// Whether a rewrite asks for another location.
    is_moved: bool,
    turns: usize,
    pub location: Option<Location>,
    /// The realm to ask a password for.
    pub realm: Option<Vec<u8>>,
    /// The code that it gets once the time of auth_delay is over.
    late: Option<u16>,
    /// limit_rate as set has it.
    pub rate: Option<u64>,
    pub id: Option<u128>,
    /// What there is to say of the cookie of userid.
    pub ids: Ids,
    /// Whether the connection has to end with this answer.
    pub closes: bool,
    /// What went out, for the log: the head, the trailer, and the number of bytes.
    pub head: Vec<u8>,
    pub trailer: Vec<u8>,
    pub sent: u64,
    /// How much of that is around the body.
    pub around: u64,
    /// The size of a packed body before and after.
    pub packed: Option<(u64, u64)>,
    /// The bytes of the request.
    pub length: u64,
    pub is_complete: bool,
    /// Whether the log is being written.
    pub is_over: bool,
    /// The size of a file that does not have the range that was asked for.
    pub unsatisfied: Option<u64>,
    /// Whether another client would get a packed file.
    pub varies: bool,
    /// What came of limit_req and limit_conn, and whether they only watch.
    pub request_limit: Option<(Verdict, bool)>,
    pub connection_limit: Option<(Verdict, bool)>,
    /// The connections that this request counts for.
    pub holds: Vec<Rc<Hold>>,
    /// The present work of another server, and each one that had the request.
    pub upstream: Option<Box<Relay>>,
    pub attempts: Vec<Attempt>,
    /// The slice of the answer that is under way.
    pub slice: Option<Box<Slice>>,
    /// An answer whose body has to be here as a whole, and is not yet.
    pub whole: Option<Box<Whole>>,
    /// Whether another answer was made of one that had to wait, or the code of the error.
    pub made: Option<Result<(), u16>>,
    /// What a thread does to the files that the request is about.
    pub work: Option<Box<Work>>,
    /// What came of the cache, and the right to get a new answer for it.
    pub kept: Option<Kept>,
    /// The Last-Modified and the ETag of an answer whose time is over, for the question whether it
    /// is still good.
    pub known: [Option<Vec<u8>>; 2],
    pub update: Option<Claim>,
    /// The fields of the last answer of one.
    pub upstream_fields: Vec<(Vec<u8>, Vec<u8>)>,
    /// Those behind the body, from a server whose client gets them, too.
    pub upstream_trailer: Vec<(Vec<u8>, Vec<u8>)>,
    /// The address there, for messages.
    pub toward: Vec<u8>,
    pub proxy_host: Option<Vec<u8>>,
    pub proxy_port: Option<Vec<u8>>,
    /// The body of the request, how much of it came, whether that is all, and whether another
    /// server has any use for it.
    pub upload: Box<Spool>,
    pub uploaded: u64,
    pub is_uploaded: bool,
    pub has_upload: bool,
    /// Whether a server got a part of it that is not here any more.
    pub is_spent: bool,
    /// Whether there was one, or may have been, that nobody gets any more.
    is_lost: bool,
    /// Whether its size was right for a location.
    is_weighed: bool,
    /// What an answer that another one stands for leaves to it: fields and its type.
    pub carried: Vec<(Vec<u8>, Vec<u8>)>,
    pub kind: Option<Vec<u8>>,
    /// The charset of X-Accel-Charset.
    pub charset: Option<Vec<u8>>,
    /// What `once` works out now, each for the one before it.
    pub under_way: Vec<usize>,
    /// What $secure_link says, once somebody asked, and $secure_link_expires.
    pub link_verdict: Option<Option<Vec<u8>>>,
    pub link_end: Option<Vec<u8>>,
    /// What a stream block has to say of its client, which makes no requests.
    pub talk: Option<Box<Talk>>,
}

/// The allocator has blocks up to this size at hand, and asks the system for larger ones.
const _: () = assert!(size_of::<Exchange>() <= 1024);

/// How many times a request may go to another URI.
const TURNS: usize = 10;

impl Exchange {
    pub fn new(
        config: Rc<Config>,
        clock: Rc<Clock>,
        link: Rc<Link>,
        request: Rc<Request>,
        server: usize,
    ) -> Self {
        let node = config.servers[server].node;
        Self {
            config,
            clock,
            number: link.requests.get(),
            link,
            real: None,
            server,
            node,
            method: request.method().into(),
            path: request.path.clone(),
            args: request.args.clone(),
            length: request.size,
            request,
            own: Vec::new(),
            groups: None,
            started: Instant::now(),
            status: 0,
            over: None,
            has_failed: false,
            is_internal: false,
            is_inner: false,
            asked_method: Vec::new(),
            is_part: false,
            depth: 0,
            pages: None,
            is_alone: false,
            is_update: false,
            beside: None,
            is_moved: false,
            turns: TURNS,
            location: None,
            realm: None,
            late: None,
            rate: None,
            ids: Ids::default(),
            id: None,
            closes: false,
            head: Vec::new(),
            trailer: Vec::new(),
            sent: 0,
            around: 0,
            packed: None,
            is_complete: false,
            is_over: false,
            unsatisfied: None,
            varies: false,
            request_limit: None,
            connection_limit: None,
            holds: Vec::new(),
            upstream: None,
            attempts: Vec::new(),
            slice: None,
            whole: None,
            work: None,
            made: None,
            kept: None,
            known: [None, None],
            update: None,
            upstream_fields: Vec::new(),
            upstream_trailer: Vec::new(),
            toward: Vec::new(),
            proxy_host: None,
            proxy_port: None,
            upload: Box::default(),
            uploaded: 0,
            is_uploaded: false,
            has_upload: false,
            is_spent: false,
            is_lost: false,
            is_weighed: false,
            is_rewritten: false,
            carried: Vec::new(),
            kind: None,
            charset: None,
            under_way: Vec::new(),
            link_verdict: None,
            link_end: None,
            talk: None,
        }
    }
    pub fn settings(&self) -> Rc<Settings> {
        Rc::clone(&self.config.nodes[self.node].settings)
    }
    pub fn server_name(&self) -> &[u8] {
        self.config.servers[self.server].name()
    }
    pub fn is_head(&self) -> bool {
        self.method == b"HEAD"
    }
    /// The code that the answer has in the end.
    pub fn final_status(&self, status: u16) -> u16 {
        self.over.unwrap_or(status)
    }

    /// The answer has a code of its own after all.
    pub fn leave_code(&mut self) {
        self.over = None;
    }

    /// Write a message about this request.
    pub fn log(&self, level: Level, text: &str) {
        let logs = &self.config.nodes[self.node].settings.error_log;
        let logs = &self.link.logs(logs)[..];
        if !logs.iter().any(|(_, least)| level <= *least) {
            return;
        }
        if let Some(talk) = self.talk.as_ref().filter(|talk| talk.is_mail) {
            let line = text.to_owned() + &self.mail_tail(talk);
            let (files, number) = (&self.config.logs, Some(self.link.number));
            return report(files, &self.clock, logs, level, number, &line);
        }
        report(
            &self.config.logs,
            &self.clock,
            logs,
            level,
            Some(self.link.number),
            &(text.to_owned() + &self.tail()),
        );
    }
    /// What a message has behind its text: which request it is about.
    pub fn tail(&self) -> String {
        let server = match self.talk {
            Some(_) => self.link.address.to_string(),
            None => shown(self.server_name()),
        };
        let kind = self.talk.as_ref().map_or("", |talk| talk.kind());
        let mut line = format!(", {kind}client: {}, server: {server}", self.client());
        for (name, value) in [
            (
                "request",
                Some(self.request.line()).filter(|line| !line.is_empty()),
            ),
            ("subrequest", Some(&self.path[..]).filter(|_| self.is_inner)),
            (
                "upstream",
                Some(&self.toward[..]).filter(|toward| !toward.is_empty()),
            ),
            ("host", self.request.field("host")),
            ("referrer", self.request.field("referer")),
        ] {
            if let Some(value) = value {
                line += &format!(", {name}: \"{}\"", shown(value));
            }
        }
        if self.talk.as_ref().is_some_and(|talk| talk.is_proxying) {
            line += &self.moved();
        }
        line
    }

    /// The answer to a request whose head holds, or how long the request has to wait for it.
    pub fn answer(&mut self) -> Result<Reply, Pending> {
        let outcome = self.by_uri();
        self.finish(outcome)
    }
    /// The answer to one whose head does not.
    pub fn refuse(&mut self, code: u16) -> Result<Reply, Pending> {
        self.closes = true;
        self.drop_body();
        // What the rest of the head said of a body, nobody knows.
        self.is_lost = true;
        let outcome = self.fail(code);
        self.finish(outcome)
    }
    /// Go on as if the request had no body. Nobody gets what is here of it, or what still comes.
    pub fn drop_body(&mut self) {
        self.is_lost |= !matches!(self.request.body, Length::Nothing | Length::Bytes(0));
        if self.request.body != Length::Nothing {
            Rc::make_mut(&mut self.request).body = Length::Nothing;
        }
        self.is_uploaded = true;
        (self.upload, self.uploaded, self.is_spent) = (Box::default(), 0, false);
    }
    /// Be a request of this server.
    pub fn begin_inner(&mut self) {
        (self.is_inner, self.is_internal, self.is_lost) = (true, true, false);
    }
    /// Have a body that is here already.
    pub fn have_upload(&mut self, body: Length, upload: Spool, size: u64) {
        Rc::make_mut(&mut self.request).body = body;
        (self.upload, self.uploaded, self.is_uploaded) = (Box::new(upload), size, true);
    }
    /// Whether the head names a body above client_max_body_size.
    fn is_too_large(&self) -> bool {
        let most = self.settings().client_max_body_size;
        most != 0 && matches!(self.request.body, Length::Bytes(length) if length > most)
    }
    /// Whether a part of the body is gone, or all of it, or is not to have an effect.
    pub fn has_lost_body(&self) -> bool {
        // No server gets a head that speaks of another number of bytes than follow it.
        let size = self.upload.size();
        let is_other = matches!(self.request.body, Length::Bytes(length) if length != size);
        // An error page can come ahead of the look at the size.
        self.is_lost
            || self.is_spent
            || self.is_uploaded && is_other
            || !self.is_weighed && self.is_too_large()
    }
    /// See to it that another server can get the body from its beginning, or goes without one. The
    /// error is a code: a request that lost its body, in whatever way, goes to a server only with
    /// GET and HEAD, because an empty upload would take the place of what is there. The answer is
    /// that method, which has to stay, or nothing where the whole body can still have a say in it.
    pub fn have_body(
        &mut self,
        settings: &Settings,
        protocol: Protocol,
    ) -> Result<Option<Vec<u8>>, u16> {
        if !self.has_lost_body() {
            return Ok(None);
        }
        let method = self.upstream_method(settings, protocol);
        if matches!(&method[..], b"GET" | b"HEAD") {
            self.drop_body();
            return Ok(Some(method));
        }
        let text = "the body of the request is gone, and without it the request goes to no server";
        self.log(Level::Error, text);
        self.has_failed = true;
        Err(if self.status < 400 { 502 } else { self.status })
    }
    /// The answer to one that has waited.
    pub fn go_on(&mut self) -> Result<Reply, Pending> {
        let outcome = match self.late.take() {
            Some(code) => Outcome::Status(code),
            None => self.behind_limits(),
        };
        self.finish(outcome)
    }
    /// Refuse a request. One without a right password waits for the time of auth_delay first.
    pub fn close(&mut self, code: u16) -> Outcome {
        let delay = self.settings().auth_delay;
        if code != 401 || delay.is_zero() {
            return Outcome::Status(code);
        }
        self.late = Some(code);
        Outcome::Wait(delay)
    }
    /// The answer to one that has its location from another, which could go on there.
    pub fn go_again(&mut self) -> Result<Reply, Pending> {
        let outcome = self.behind_mirrors();
        self.finish(outcome)
    }
    pub fn finish(&mut self, mut outcome: Outcome) -> Result<Reply, Pending> {
        loop {
            outcome = match outcome {
                Outcome::Reply(reply) => match self.remake(reply) {
                    Ok(reply) => return Ok(reply),
                    Err(Stop::Wait) => return Err(Pending::Upstream),
                    Err(Stop::Code(code)) => {
                        self.end_upstream();
                        self.location = None;
                        match self.fail(code) {
                            // The page of the server itself is no picture, and needs to be none.
                            Outcome::Reply(page) => return Ok(page),
                            outcome => outcome,
                        }
                    }
                },
                Outcome::Wait(time) => return Err(Pending::Time(time)),
                Outcome::Upstream => return Err(Pending::Upstream),
                Outcome::Status(code) => self.fail(code),
                Outcome::Uri(path, args) => {
                    self.is_internal = true;
                    self.groups = None;
                    (self.path, self.args) = (path, args);
                    match self.turn("internally redirecting to") {
                        true => self.by_uri(),
                        false => self.fail(500),
                    }
                }
                Outcome::Named(name) => self.by_name(&name),
            };
        }
    }
    /// Count another URI. False means that there were too many.
    fn turn(&mut self, doing: &str) -> bool {
        if self.turns == 0 {
            let path = shown(&self.path);
            let text = format!("rewrite or internal redirection cycle while {doing} \"{path}\"");
            self.log(Level::Error, &text);
            // An error page would only go on with it.
            (self.has_failed, self.over) = (true, None);
            return false;
        }
        self.turns -= 1;
        true
    }

    fn by_uri(&mut self) -> Outcome {
        self.node = self.config.servers[self.server].node;
        self.find_client();
        if let Flow::Leave(outcome) = self.steps(self.node) {
            return outcome;
        }
        // The look for a location that a rewrite asks for comes now in any case.
        self.is_moved = false;
        self.by_location()
    }
    fn by_name(&mut self, name: &[u8]) -> Outcome {
        let server = self.config.servers[self.server].node;
        let Some(&node) = self.config.nodes[server].named.get(name) else {
            let name = shown(name);
            self.log(
                Level::Error,
                &format!("could not find named location \"{name}\""),
            );
            (self.has_failed, self.over) = (true, None);
            return Outcome::Status(500);
        };
        self.is_internal = true;
        if !self.turn("redirecting to named location") {
            return Outcome::Status(500);
        }
        self.node = node;
        self.leave_place();
        self.take_method();
        self.within()
    }
    /// Forget what only the location of before had.
    fn leave_place(&mut self) {
        self.is_rewritten = false;
        (self.proxy_host, self.proxy_port) = (None, None);
    }
    /// Look for the location of the URI, and go on in it.
    fn by_location(&mut self) -> Outcome {
        let config = Rc::clone(&self.config);
        self.node = config.servers[self.server].node;
        self.leave_place();
        let mut lacks_slash = false;
        if let Some((node, _)) = self.find(self.node) {
            self.node = node;
            // A location for a folder at another server is not for the name without its slash.
            let name = match &config.nodes[node].kind {
                Kind::Prefix(name, _) => &name[..],
                _ => b"",
            };
            lacks_slash = name.len() > self.path.len();
        }
        let is_hidden = config.nodes[self.node].internal && !self.is_internal;
        self.take_method();
        if is_hidden {
            return Outcome::Status(404);
        }
        if lacks_slash {
            self.location = Some(Location::new(self.with_slash()));
            return Outcome::Status(301);
        }
        let is_too_large = self.is_too_large();
        if let Length::Bytes(length) = self.request.body {
            if is_too_large && !self.has_failed {
                self.log(
                    Level::Error,
                    &format!("client intended to send too large body: {length} bytes"),
                );
                self.closes = true;
                self.drop_body();
                return Outcome::Status(413);
            }
        }
        self.is_weighed |= !is_too_large;
        self.within()
    }
    /// The present URI with a slash at the end of its path, for a redirect.
    pub fn with_slash(&self) -> Vec<u8> {
        let mut to = encode(&self.path, Escaped::Path);
        to.push(b'/');
        if let Some(args) = self.args.as_deref().filter(|args| !args.is_empty()) {
            to.push(b'?');
            to.extend(args);
        }
        to
    }
    /// Go to the block of limit_except, if there is one for the method. It has the settings of the
    /// location and its own, but not the steps and the files of try_files.
    fn take_method(&mut self) {
        if let Some((methods, others)) = &self.config.nodes[self.node].limit {
            if !methods.contains(&self.method) {
                self.node = *others;
            }
        }
    }
    /// The location for the URI within a block, and whether the search ends with it.
    fn find(&mut self, around: usize) -> Option<(usize, bool)> {
        let config = Rc::clone(&self.config);
        let around = &config.nodes[around];
        if let Some(&node) = around.exact.get(&self.path) {
            return Some((node, true));
        }
        let is_folder = |(name, node): &&(Vec<u8>, usize)| {
            let bare = name.strip_suffix(b"/");
            config.nodes[*node].pass.is_some() && bare == Some(&self.path[..])
        };
        if let Some((_, node)) = around.prefixes.iter().find(is_folder) {
            return Some((*node, true));
        }
        let longest = around
            .prefixes
            .iter()
            .find(|(name, _)| self.path.starts_with(name));
        let mut found = longest.map(|(_, node)| (*node, false));
        if let Some((node, _)) = found {
            if let Some(inner) = self.find(node) {
                found = Some(inner);
            }
            let is_last = matches!(config.nodes[node].kind, Kind::Prefix(_, true));
            if is_last || found.is_some_and(|(_, is_last)| is_last) {
                return found.map(|(node, _)| (node, true));
            }
        }
        for &node in &around.patterns {
            let Kind::Like(pattern) = &config.nodes[node].kind else {
                continue;
            };
            if let Some(groups) = pattern.captures(&self.path) {
                self.matched(pattern, self.path.clone(), groups);
                let inner = self.find(node).map_or(node, |(node, _)| node);
                return Some((inner, true));
            }
        }
        found
    }

    /// Everything that a location does, or a server for a URI that has none.
    fn within(&mut self) -> Outcome {
        // The steps of the server came ahead of the look for a location.
        let is_server = self.node == self.config.servers[self.server].node;
        let flow = match is_server {
            true => Flow::On,
            false => self.steps(self.node),
        };
        match flow {
            Flow::Leave(outcome) => return outcome,
            _ if self.is_moved => {
                self.is_moved = false;
                return match self.turn("processing") {
                    true => self.by_location(),
                    false => Outcome::Status(500),
                };
            }
            _ => (),
        }
        self.find_client();
        match self.limit_requests() {
            Ok(Duration::ZERO) => self.behind_limits(),
            Ok(time) => Outcome::Wait(time),
            Err(code) => Outcome::Status(code),
        }
    }
    /// What is left once limit_req lets a request go on.
    fn behind_limits(&mut self) -> Outcome {
        if let Err(code) = self.limit_connections() {
            return Outcome::Status(code);
        }
        // Nobody asks a request of this server who it is.
        if self.is_inner {
            return self.behind_access();
        }
        match self.admit() {
            Entry::Open => self.behind_access(),
            Entry::Ask(path, denied) => self.ask_leave(&path, denied),
            Entry::Closed(code) => self.close(code),
        }
    }
    /// What is left for a request that may have an answer.
    pub fn behind_access(&mut self) -> Outcome {
        if let Some(outcome) = self.try_files() {
            return outcome;
        }
        let has_mirrors = !self.is_inner && !self.settings().mirror.is_empty();
        match has_mirrors.then(|| self.mirror()) {
            Some(Ok(false)) => Outcome::Upstream,
            Some(Err(code)) => self.lose_body(code),
            _ => self.behind_mirrors(),
        }
    }
    pub fn behind_mirrors(&mut self) -> Outcome {
        let node = &self.config.nodes[self.node];
        match (node.maker, node.pass.clone()) {
            (Some(Maker::Tally), _) => self.tally(),
            (Some(Maker::Pixel), _) => content::pixel(self),
            (Some(Maker::Mp4 | Maker::Flv), _) => content::find(self),
            (None, Some(pass)) => self.proxy(&pass),
            (None, None) => dav::answer(self).unwrap_or_else(|| content::find(self)),
        }
    }

    /// Give the variables of a stream block their values.
    pub fn set_all(&mut self) {
        let _ = self.steps(self.node);
    }
    fn steps(&mut self, node: usize) -> Flow {
        let config = Rc::clone(&self.config);
        for step in &config.nodes[node].steps {
            match step {
                Step::Break => {
                    self.is_moved = false;
                    return Flow::Stop;
                }
                Step::Set(var, value) => {
                    let value = self.expand(value);
                    self.set(var, value);
                }
                Step::Return(code, value) => {
                    self.status = self.final_status(*code);
                    let value = value.as_ref().map(|value| self.expand(value));
                    return Flow::Leave(self.give(*code, value));
                }
                Step::If(condition, inside) => {
                    if self.holds(condition) {
                        self.node = *inside;
                        match self.steps(*inside) {
                            Flow::On => (),
                            end => return end,
                        }
                    }
                }
                Step::Rewrite(rewrite) => match self.rewrite(rewrite) {
                    Flow::On => (),
                    end => return end,
                },
            }
        }
        Flow::On
    }
    /// Give a variable a value that the configuration sets.
    pub fn set(&mut self, var: &Var, value: Vec<u8>) {
        match var {
            Var::Own(number) => self.set_own(*number, value),
            Var::Args => self.args = Some(value),
            _ => {
                self.rate = crate::units::size(&value);
                if self.rate.is_none() {
                    let text = format!("invalid $limit_rate \"{}\"", shown(&value));
                    self.log(Level::Error, &text);
                }
            }
        }
    }
    fn give(&mut self, code: u16, value: Option<Vec<u8>>) -> Outcome {
        match (code, value) {
            (301 | 302 | 303 | 307 | 308, value) => {
                self.location = Some(Location::new(value.unwrap_or_default()));
                Outcome::Status(code)
            }
            (_, Some(text)) if !text.is_empty() => {
                Outcome::Reply(Reply::text(code, content::kind(self), text))
            }
            // The copy of the client is of whatever this would have been.
            (304, _) => Outcome::Reply(Reply::text(code, content::kind(self), Vec::new())),
            (300.., _) => Outcome::Status(code),
            _ => Outcome::Reply(Reply::text(code, content::kind(self), Vec::new())),
        }
    }
    fn holds(&mut self, condition: &Condition) -> bool {
        match condition {
            Condition::True(value) => {
                let value = self.expand(value);
                !value.is_empty() && value != b"0"
            }
            Condition::Equal(value, other, is_not) => {
                (self.expand(value) == self.expand(other)) != *is_not
            }
            Condition::Like(value, pattern, is_not) => {
                let text = self.expand(value);
                let groups = pattern.captures(&text);
                let has_matched = groups.is_some();
                match groups {
                    Some(groups) => self.matched(pattern, text, groups),
                    None => self.groups = None,
                }
                has_matched != *is_not
            }
            Condition::File(test, path, is_not) => {
                let path = self.expand(path);
                let is_so = self.facts(&path).is_some_and(|found| match test {
                    Test::File => found.is_file,
                    Test::Directory => found.is_folder,
                    Test::Exists => true,
                    Test::Executable => found.is_program,
                });
                is_so != *is_not
            }
        }
    }
    fn rewrite(&mut self, rewrite: &Rewrite) -> Flow {
        let logs = self.settings().rewrite_log;
        let pattern = String::from_utf8_lossy(&rewrite.pattern.text);
        let Some(groups) = rewrite.pattern.captures(&self.path) else {
            self.groups = None;
            if logs {
                let text = format!("\"{pattern}\" does not match \"{}\"", shown(&self.path));
                self.log(Level::Notice, &text);
            }
            return Flow::On;
        };
        if logs {
            let text = format!("\"{pattern}\" matches \"{}\"", shown(&self.path));
            self.log(Level::Notice, &text);
        }
        self.matched(&rewrite.pattern, self.path.clone(), groups);
        let is_redirect = matches!(rewrite.then, Then::Redirect(_));
        let mut path = match is_redirect {
            true => plain_path(&self.expand_encoded(&rewrite.to)),
            false => self.expand(&rewrite.to),
        };
        let new = rewrite.args.as_ref().map(|args| self.expand_encoded(args));
        let old = self
            .args
            .clone()
            .filter(|old| rewrite.keeps_args && !old.is_empty());
        let args = match (new, old) {
            (Some(mut new), Some(old)) => {
                if !new.is_empty() {
                    new.push(b'&');
                }
                new.extend(old);
                Some(new)
            }
            (None, None) if rewrite.keeps_args => self.args.clone(),
            (new, old) => new.or(old),
        };
        if let Then::Redirect(code) = rewrite.then {
            if let Some(args) = args.filter(|args| !args.is_empty()) {
                path.push(b'?');
                path.extend(args);
            }
            if logs {
                self.log(
                    Level::Notice,
                    &format!("rewritten redirect: \"{}\"", shown(&path)),
                );
            }
            self.status = code;
            self.location = Some(Location::new(path));
            return Flow::Leave(Outcome::Status(code));
        }
        if logs {
            let args = shown(args.as_deref().unwrap_or_default());
            let text = format!("rewritten data: \"{}\", args: \"{args}\"", shown(&path));
            self.log(Level::Notice, &text);
        }
        if path.is_empty() {
            self.log(Level::Error, "the rewritten URI has a zero length");
            return Flow::Leave(Outcome::Status(500));
        }
        (self.path, self.args) = (path, args);
        self.is_internal = true;
        self.is_moved = rewrite.then != Then::Break;
        self.is_rewritten = rewrite.then == Then::Break;
        match rewrite.then {
            Then::Next => Flow::On,
            _ => Flow::Stop,
        }
    }
    /// Fill in a value whose groups become a part of an address.
    fn expand_encoded(&mut self, value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        for part in value.0.iter() {
            match part {
                Part::Group(number) => {
                    out.extend(encode(
                        self.group(*number).unwrap_or_default(),
                        Escaped::Query,
                    ));
                }
                part => out.extend(self.expand(&Value(Rc::new([part.clone()])))),
            }
        }
        out
    }

    /// The access rules, the password, and whether auth_request has a say.
    fn admit(&mut self) -> Entry {
        let settings = self.settings();
        let verdict = access::verdict(&settings.access, self.address());
        if verdict == Some(true) && settings.satisfy_any {
            return Entry::Open;
        }
        if verdict == Some(false) && !settings.satisfy_any {
            self.log(Level::Error, "access forbidden by rule");
            return Entry::Closed(403);
        }
        let result = self.password(&settings);
        let denied = match result {
            Some(Err(code)) => Some(code),
            Some(Ok(())) if settings.satisfy_any => return Entry::Open,
            _ => verdict.filter(|allows| !allows).map(|_| 403),
        };
        if let Some(path) = &settings.auth_request {
            if denied.is_none() || settings.satisfy_any {
                return Entry::Ask(Rc::clone(path), denied);
            }
        }
        if result.is_none() && denied.is_some() {
            self.log(Level::Error, "access forbidden by rule");
        }
        denied.map_or(Entry::Open, Entry::Closed)
    }
    /// Whether the password is right, or nothing where none is asked for.
    fn password(&mut self, settings: &Settings) -> Option<Result<(), u16>> {
        let (Some(realm), Some(file)) = (&settings.auth_basic, &settings.auth_basic_user_file)
        else {
            return None;
        };
        let realm = self.expand(realm);
        if realm == b"off" {
            return None;
        }
        let ask = |this: &mut Self| {
            this.realm = Some(realm.clone());
            Some(Err(401))
        };
        let field = self.request.field("authorization");
        let Some((user, password)) = field.and_then(access::credentials) else {
            self.log(
                Level::Info,
                "no user/password was provided for basic authentication",
            );
            return ask(self);
        };
        let path = self.expand(file);
        if self.leads_out(&path, file, b"") {
            self.log_outside(&path);
            return Some(Err(403));
        }
        let bytes = match std::fs::read(as_path(&path)) {
            Ok(bytes) => bytes,
            Err(error) => {
                let is_missing = matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                );
                let level = if is_missing {
                    Level::Error
                } else {
                    Level::Crit
                };
                self.log(level, &failure("open()", &path, &error));
                return Some(Err(if is_missing { 403 } else { 500 }));
            }
        };
        let name = shown(&user);
        let stored = access::stored(&bytes, &user);
        // The time of the answer must not tell whether the user exists.
        let is_right = stored.map(|(stored, _)| access::is_right(stored, &password));
        if !stored.is_some_and(|(_, is_own)| is_own) {
            let path = shown(&path);
            self.log(
                Level::Error,
                &format!("user \"{name}\" was not found in \"{path}\""),
            );
            return ask(self);
        }
        let why = match is_right {
            Some(Ok(true)) => return Some(Ok(())),
            Some(Err(why)) => why,
            _ => "password mismatch",
        };
        self.log(Level::Error, &format!("user \"{name}\": {why}"));
        ask(self)
    }

    fn try_files(&mut self) -> Option<Outcome> {
        let config = Rc::clone(&self.config);
        let tries = config.nodes[self.node].tries.as_ref()?;
        for one in &tries.tries {
            let (value, wants_directory) = match one {
                Try::File(value) => (value, false),
                Try::Directory(value) => (value, true),
            };
            let path = self.expand(value);
            let file = self.file_path(&path);
            if self.is_outside(&file, &path) {
                continue;
            }
            let found = self.facts(&file);
            if found.is_some_and(|found| found.is_folder == wants_directory) {
                self.path = path;
                return None;
            }
        }
        Some(match &tries.last {
            Fallback::Code(code) => Outcome::Status(*code),
            Fallback::To(value) => self.go(value),
        })
    }
    /// What there is to know of a file that is only looked for.
    fn facts(&mut self, file: &[u8]) -> Option<Facts> {
        let missing = match opened::find(self, file, false) {
            Ok(found) => return Some(found.facts),
            Err(missing) => missing,
        };
        // One that is not there is what the question was about.
        let is_absent = |number| matches!(number, 2 | 13 | 20 | 36 | 63);
        if missing
            .error
            .raw_os_error()
            .is_some_and(|own| !is_absent(own))
        {
            self.log(Level::Crit, &failure(missing.call, file, &missing.error));
        }
        None
    }
    /// Look whether the folder is there that the files of the request are in. The error has it.
    pub fn look_at_root(&mut self) -> Result<(), (Vec<u8>, io::Error)> {
        let root = self.root();
        match std::fs::metadata(as_path(&root)) {
            Ok(_) => Ok(()),
            Err(error) => Err((root, error)),
        }
    }
    /// Go to a named location, or to a URI with its arguments.
    fn go(&mut self, value: &Value) -> Outcome {
        let to = self.expand(value);
        self.go_to(&to)
    }
    /// Whether an error page can still stand for an answer.
    pub fn may_fail(&self) -> bool {
        !self.has_failed
    }
    /// Go where the answer of another server says, which has a URI in its encoded form.
    pub fn go_encoded(&mut self, to: &[u8]) -> Outcome {
        if !self.is_head() {
            self.method = b"GET".to_vec();
        }
        let end = to.iter().position(|byte| *byte == b'?');
        match self.go_to(to) {
            Outcome::Uri(_, args) => Outcome::Uri(decode(&to[..end.unwrap_or(to.len())]), args),
            outcome => outcome,
        }
    }
    fn go_to(&mut self, to: &[u8]) -> Outcome {
        let to = to.to_vec();
        if to.starts_with(b"@") {
            return Outcome::Named(to);
        }
        match to.iter().position(|byte| *byte == b'?') {
            Some(place) => Outcome::Uri(to[..place].into(), Some(to[place + 1..].into())),
            None => Outcome::Uri(to, Some(Vec::new())),
        }
    }

    /// The document root, or what stands for it.
    pub fn root(&mut self) -> Vec<u8> {
        let settings = self.settings();
        let value = &settings.root.value;
        let root = match value.plain() {
            Some(root) => root.into(),
            // It can have a variable that has the root in it, such as $request_filename.
            None => {
                let root = self.once(ROOT, "document_root", |x| x.expand(value));
                root.unwrap_or_default()
            }
        };
        // A value that begins with text got the prefix when the configuration was read.
        let is_whole = root.starts_with(b"/") || matches!(value.0.first(), Some(Part::Text(_)));
        match is_whole {
            true => root,
            false => [&self.config.prefix[..], &root].concat(),
        }
    }
    /// The file for a URI.
    pub fn file_path(&mut self, path: &[u8]) -> Vec<u8> {
        let mut file = self.root();
        file.extend(self.behind_root(path));
        file
    }
    /// The part of a URI that goes behind the root.
    fn behind_root<'a>(&self, path: &'a [u8]) -> &'a [u8] {
        match self.config.nodes[self.node].settings.root.strip {
            Strip::Nothing => path,
            Strip::Prefix(size) if self.is_below(size, path) => &path[size..],
            Strip::Prefix(_) => path,
            Strip::Whole => b"",
        }
    }
    /// Whether a path stands for the folder itself that root or alias names. Under a pattern,
    /// nobody can tell.
    pub fn is_root(&self, path: &[u8]) -> bool {
        let strip = &self.config.nodes[self.node].settings.root.strip;
        let is_pattern = matches!(strip, Strip::Whole);
        !is_pattern && self.behind_root(path).iter().all(|byte| *byte == b'/')
    }
    /// Whether another path is in the location of the present one.
    pub fn is_beside(&mut self, path: &[u8]) -> bool {
        let server = self.config.servers[self.server].node;
        let own = std::mem::replace(&mut self.path, path.into());
        let groups = self.groups.take();
        let other = self.find(server);
        self.path = own;
        let own = self.find(server);
        self.groups = groups;
        other.map(|(node, _)| node) == own.map(|(node, _)| node)
    }
    /// Whether the file of a URI lies elsewhere than the configuration says.
    pub fn is_outside(&mut self, file: &[u8], path: &[u8]) -> bool {
        let settings = self.settings();
        let behind = self.behind_root(path);
        self.leads_out(file, &settings.root.value, behind)
    }
    /// Whether FILE, which is VALUE with BEHIND behind it, has a `..` that the configuration does
    /// not have in its own words. One can also come of two parts, such as a dot of the
    /// configuration and a dot of the client.
    pub fn leads_out(&mut self, file: &[u8], value: &Value, behind: &[u8]) -> bool {
        if !is_unsafe(file) {
            return false;
        }
        let mut is_own = Vec::with_capacity(file.len());
        for part in value.0.iter() {
            let mut text = Vec::new();
            self.part(part, &mut text);
            is_own.resize(is_own.len() + text.len(), matches!(part, Part::Text(_)));
        }
        // What is there more is the prefix.
        let Some(ahead) = file.len().checked_sub(is_own.len() + behind.len()) else {
            return true;
        };
        is_own.splice(0..0, std::iter::repeat_n(true, ahead));
        // Every URI begins with a slash.
        is_own.push(behind.starts_with(b"/"));
        climbs(file, &is_own)
    }
    /// Say why the request gets an error, whose code is the answer here.
    pub fn refused(&self, code: u16, text: &str) -> u16 {
        self.log(Level::Error, text);
        code
    }
    pub fn log_outside(&self, file: &[u8]) {
        let shown = shown(file);
        self.log(
            Level::Error,
            &format!("\"{shown}\" leads out of its folder"),
        );
    }
    /// Whether a path begins with the name of the location that has the alias, whose name has
    /// SIZE bytes. The present block may lie anywhere within it.
    fn is_below(&self, size: usize, path: &[u8]) -> bool {
        let nodes = &self.config.nodes;
        std::iter::successors(Some(self.node), |node| nodes[*node].outer).any(|node| {
            match &nodes[node].kind {
                Kind::Exact(name) | Kind::Prefix(name, _) => {
                    name.len() == size && path.starts_with(name)
                }
                _ => false,
            }
        })
    }

    /// What error_page says of a code, or its page.
    fn fail(&mut self, code: u16) -> Outcome {
        self.status = match code {
            494..=497 => 400,
            code => code,
        };
        // Nobody waits for the answer to a request that was never whole.
        if matches!(code, 408 | 444 | 499) {
            return Outcome::Reply(Reply {
                status: code,
                is_silent: true,
                ..Reply::default()
            });
        }
        // What comes behind such a request, or from a server in trouble, is not to be trusted.
        self.closes |= matches!(code, 400 | 413 | 414 | 497 | 500 | 501);
        let settings = self.settings();
        if !self.has_failed {
            let page = settings
                .error_page
                .iter()
                .find(|page| page.codes.contains(&code));
            if let Some(page) = page {
                self.has_failed = !settings.recursive_error_pages;
                self.over = match page.answer {
                    Answer::Same => Some(self.status),
                    Answer::Own => None,
                    Answer::Code(code) => Some(code),
                };
                let to = self.expand(&page.to);
                if to.starts_with(b"/") || to.starts_with(b"@") {
                    if to.starts_with(b"/") && !self.is_head() {
                        self.method = b"GET".to_vec();
                    }
                    return self.go(&Value::text(&to));
                }
                let status = match self.over {
                    Some(code @ (301 | 302 | 303 | 307 | 308)) => code,
                    _ => 302,
                };
                (self.over, self.status) = (None, status);
                self.location = Some(Location { to, is_here: false });
                return Outcome::Reply(self.page(status));
            }
        }
        self.over = None;
        Outcome::Reply(self.page(code))
    }
    /// The page of a code. For Internet Explorer, msie_refresh has one that goes on by itself in
    /// place of a redirect.
    fn page(&mut self, code: u16) -> Reply {
        let agent = self.request.field("user-agent").unwrap_or_default();
        let is_msie = agent.windows(5).any(|part| part == b"MSIE ");
        if !matches!(code, 301 | 302) || !is_msie || !self.settings().msie_refresh {
            return pages::standard(self, code);
        }
        let to = self.location.take().map(|location| location.to);
        let to: Vec<u8> = to.into_iter().flatten().collect();
        pages::refresh(&to)
    }
}

impl Location {
    /// An address as a configuration has it. A path is one on this server.
    pub fn new(to: Vec<u8>) -> Self {
        Self {
            is_here: to.starts_with(b"/"),
            to,
        }
    }
}

pub fn as_path(bytes: &[u8]) -> &Path {
    Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes))
}
/// Whether a path has a `..` at all, or a byte that no path can have.
pub fn is_unsafe(path: &[u8]) -> bool {
    path.contains(&0) || path.split(|byte| *byte == b'/').any(|part| part == b"..")
}
/// Whether a path has a `..` of which a byte, or a slash beside it, is not marked as the
/// configuration's own. What lies behind the marks is not.
fn climbs(path: &[u8], is_own: &[bool]) -> bool {
    let is_own = |at: usize| at >= path.len() || is_own.get(at) == Some(&true);
    let mut start = 0;
    path.contains(&0)
        || path.split(|byte| *byte == b'/').any(|part| {
            let (from, end) = (start, start + part.len());
            start = end + 1;
            part == b".." && !(from.saturating_sub(1)..=end).all(is_own)
        })
}
/// The path of a redirect. What came in from a group is in its encoded form, of which a path
/// needs only a part.
fn plain_path(path: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(path.len());
    let mut at = 0;
    while let Some(&byte) = path.get(at) {
        let next = path.get(at..at + 3).filter(|_| byte == b'%').map(decode);
        match next.as_deref() {
            Some([plain @ (b'&' | b'+' | b';' | b'<' | b'>')]) => {
                out.push(*plain);
                at += 3;
            }
            // The arguments keep theirs.
            Some(b"?") => {
                out.push(b'?');
                out.extend(&path[at + 3..]);
                return out;
            }
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

#[test]
fn paths_that_climb() {
    // Capital letters stand for what a client sent.
    let of = |shape: &str| {
        let is_own: Vec<bool> = shape
            .chars()
            .map(|letter| !letter.is_ascii_uppercase())
            .collect();
        let path = shape
            .to_ascii_lowercase()
            .replace('d', ".")
            .replace('s', "/");
        climbs(path.as_bytes(), &is_own)
    };
    for good in [
        "/a/../b",
        "../a/X",
        "/a/..",
        "/a/..b/X",
        "/a/X/../b",
        "/a/DDX",
        "/a/D",
    ] {
        assert!(!of(good), "{good}");
    }
    for bad in [
        "/a/DDSX", "/a/.D", "/a/D.", "/a/XSDD", "/aS../b", "/a/..Sb", "DDSa", "/a/DD/b",
    ] {
        assert!(of(bad), "{bad}");
    }
    assert!(climbs(b"/a\0", &[true; 3]) && climbs(b"/a/../b", &[true; 3]));
}
