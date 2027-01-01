//! One connection (RFC 9000): what it knows, and what arrives. It has no
//! socket and no clock. The caller passes datagrams in, sends those that come
//! out, and passes the messages of the handshake between it and TLS.
use crate::packet::{reveal, whole_number, Head, Kind, VERSION};
use crate::recovery::{Congestion, Trip};
use crate::stream::{Part, Receiver, Sender};
use crate::wire::{acknowledged, code, put, Frame, Input, Parameters};
use crate::{Fault, Ranges};
use bu_tls::quic::{random, retry_tag, same, Event, Keys, Level};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

#[cfg(test)]
mod damaged;
mod send;
mod streams;
#[cfg(test)]
mod tests;
pub use streams::Read;
use streams::{Stream, WINDOW};

/// The least size of a datagram that every path carries (section 14).
const SMALLEST: usize = 1200;
/// How long this side waits before it acknowledges one packet, and the unit
/// of that time in its frames, as a power of two (section 18.2).
const DELAY: Duration = Duration::from_millis(10);
const EXPONENT: u32 = 3;
/// How long a connection stays without a packet.
const IDLE: Duration = Duration::from_secs(30);

/// Where the datagrams of a connection go and come from: the address of the
/// other side, and the one of this side where it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Way {
    pub peer: SocketAddr,
    pub local: Option<IpAddr>,
}
/// What a server lets a client do.
#[derive(Clone, Debug)]
pub struct Limits {
    /// How long a connection stays without a packet.
    pub idle: Duration,
    /// How many streams that go both ways a client can have open.
    pub streams: u64,
    /// How many bytes of a stream may wait for their reader.
    pub window: u64,
    /// How many connection IDs of the client this side keeps.
    pub ids: u64,
    /// The largest datagram that this side takes.
    pub largest: u64,
}

/// What a packet carried, for when it arrives or gets lost.
#[derive(Debug)]
enum Item {
    /// The packets up to this one were acknowledged.
    Ack(u64),
    Crypto(Part),
    Stream(u64, Part),
    Control(Control),
    /// The datagram had this size to find out whether the path carries it.
    Probe(usize),
}
/// A frame that goes again when it gets lost, with what is true by then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Control {
    Done,
    /// Another connection ID of this side, by its number.
    Name(u64),
    /// The token for the next connection of the client.
    Gift,
    Retire(u64),
    MaxData,
    MaxStreamData(u64),
    /// For streams that go one way, or both.
    MaxStreams(bool),
    Reset(u64),
    Stop(u64),
    Ping,
}
#[derive(Debug)]
struct Sent {
    number: u64,
    at: Instant,
    size: usize,
    items: Vec<Item>,
}

/// The packets of one level, which have their own numbers (section 12.3).
#[derive(Default)]
struct Space {
    /// The keys of this side, and those of the other side.
    keys: Option<Box<(Keys, Keys)>>,
    next: u64,
    /// The largest number that the other side acknowledged.
    acknowledged: Option<u64>,
    /// The packets without an answer that have to get one, in order.
    open: VecDeque<Sent>,
    /// Those that counted as lost a short while ago, each with the time and the number of times
    /// that the window had shrunk by then.
    gone: VecDeque<(Sent, Instant, u32)>,
    /// When the last one of them went out.
    elicited: Option<Instant>,
    /// When the next one of them counts as lost.
    late: Option<Instant>,
    /// How many packets go out whatever the congestion says.
    probes: u8,
    /// The packets that arrived, without those below `floor`, and the largest
    /// of them.
    seen: Ranges,
    floor: u64,
    newest: Option<(u64, Instant)>,
    /// How many packets this side has to acknowledge, and by when.
    owed: u32,
    due: Option<Instant>,
    /// How many packets more get an answer at once, as some got lost.
    quick: u8,
    send: Sender,
    receive: Receiver,
    /// How many bytes of the handshake went on to TLS.
    read: u64,
}
impl Space {
    fn known(&self, number: u64) -> bool {
        number < self.floor || self.seen.has(number)
    }
    fn arrived(&mut self, number: u64, eliciting: bool, now: Instant, hurry: bool) {
        // More runs than this do not fit in a small ACK frame.
        const RUNS: usize = 32;
        self.seen.add(number, number + 1);
        while self.seen.len() > RUNS {
            let first = self.seen.first().map_or(0, |run| run.1);
            self.forget(first);
        }
        let expected = self.newest.map_or(0, |(last, _)| last + 1);
        if number >= expected {
            self.newest = Some((number, now));
        }
        if eliciting {
            // Section 13.2.1.
            self.owed += 1;
            // After a loss the window of the other side can be so small that
            // it waits for each answer.
            const QUICK: u8 = 16;
            self.quick = if number == expected {
                self.quick.saturating_sub(1)
            } else {
                QUICK
            };
            let hurry = hurry || self.owed > 1 || self.quick > 0;
            let due = if hurry { now } else { now + DELAY };
            self.due = Some(self.due.map_or(due, |old| old.min(due)));
        }
    }
    fn forget(&mut self, end: u64) {
        self.seen.remove(0, end);
        self.floor = self.floor.max(end);
    }
}

/// The connection IDs that the other side gave to itself (section 5.1).
struct Names {
    /// Each with its number and the token of a stateless reset. The first one
    /// is in use.
    list: Vec<(u64, Vec<u8>, Option<[u8; 16]>)>,
    retired: u64,
}

/// How large a datagram the path carries (section 14.3).
#[derive(Clone)]
struct Path {
    size: usize,
    /// The sizes that are left to try, and how often the first one was lost.
    sizes: VecDeque<usize>,
    losses: u8,
    trying: bool,
}
impl Path {
    fn new(sizes: VecDeque<usize>) -> Self {
        Self {
            size: SMALLEST,
            sizes,
            losses: 0,
            trying: false,
        }
    }
}
/// What this side knew of the way to a client before the client moved.
struct Before {
    way: Option<Way>,
    trip: Trip,
    congestion: Congestion,
    path: Path,
}
/// A way that a client has moved to, as long as it did not show that it is
/// there (section 9.3).
struct Tried {
    /// What it has to send back.
    data: [u8; 8],
    /// Whether that has to go out, when it does again, and when to give up.
    due: bool,
    again: Instant,
    until: Instant,
    before: Before,
}
/// The answers to the challenges of one datagram, which go back together to where
/// that came from, and its size.
type Answer = (Vec<[u8; 8]>, Option<Way>, usize);
/// More gaps than this between the bytes that arrived, on all streams together,
/// mean an attack on the memory of this side.
const GAPS: usize = 10_000;

pub struct Connection {
    server: bool,
    local: Parameters,
    remote: Option<Parameters>,
    spaces: [Space; 3],
    /// The connection ID of this side that the handshake uses, and all that
    /// count, each with its number and the token of a stateless reset.
    own: Vec<u8>,
    names: Vec<(u64, Vec<u8>, [u8; 16])>,
    named: u64,
    /// Those that the other side gave back.
    gone: Vec<Vec<u8>>,
    theirs: Names,
    /// Where the client is, where the present datagram came from with its size,
    /// and where the last one of this side goes.
    way: Option<Way>,
    came: (Option<Way>, usize),
    to: Option<Way>,
    /// Since when it is there. Packets from before say nothing about the way.
    since: Option<Instant>,
    tried: Option<Tried>,
    answers: VecDeque<Answer>,
    /// Whether the last of them is for the present datagram.
    is_asked: bool,
    /// Where the client sent its first packet, and the ID of the server that
    /// answered with a Retry.
    first: Vec<u8>,
    retry: Option<Vec<u8>>,
    /// The token of a client, and the one that a server gives it.
    token: Vec<u8>,
    gift: Vec<u8>,
    /// The ID that the other side chose at first.
    chosen: Option<Vec<u8>>,
    /// The handshake is complete, and it is confirmed (RFC 9001 section 4.1).
    complete: bool,
    confirmed: bool,
    /// The other side knows that this one has its address (section 8.1).
    validated: bool,
    /// The bytes that arrived and that went out until then.
    counts: (usize, usize),
    /// Packets that came before their keys.
    early: Vec<Vec<u8>>,
    /// The keys of the early data of a client, and until when they count behind the handshake.
    ahead: Option<(Box<Keys>, Option<Instant>)>,

    /// The phase of the keys (RFC 9001 section 6), the ones before and after
    /// those of the other side, and until when the ones before count.
    turn: bool,
    before: Option<(Keys, Instant)>,
    after: Option<Keys>,
    /// The first packets of this phase that arrived and that went out.
    phase: (Option<u64>, u64),
    sealed: u64,
    refused: u64,

    trip: Trip,
    congestion: Congestion,
    flying: usize,
    /// The window or the pace held this side back.
    full: bool,
    resume: Option<Instant>,
    tries: u32,
    path: Path,
    /// When something last arrived, or went out as the first after that.
    active: Instant,
    asked: bool,

    streams: BTreeMap<u64, Stream>,
    /// Those that may have something to send.
    ready: BTreeSet<(u8, u64)>,
    controls: BTreeSet<Control>,
    /// For streams that go both ways, and for those that go one way.
    opened: [u64; 2],
    may_open: [u64; 2],
    accepted: [u64; 2],
    allowed: [u64; 2],
    fresh: VecDeque<u64>,
    /// The streams with news for a server.
    news: BTreeSet<u64>,
    /// The bytes of all streams that went out, and the most that they may be.
    sent: (u64, u64),
    /// How many there are, with those that did not go out yet.
    wrote: u64,
    /// The stream whose data went out last.
    served: u64,
    /// The bytes that arrived, and the most that may arrive.
    arrived: u64,
    window: u64,
    /// How many may wait for a reader on each stream, and on all of them.
    windows: (u64, u64),
    /// How many parts wait behind a gap on all streams.
    gaps: usize,

    over: Option<Fault>,
    /// The code to end the connection with, and whether that has to go out.
    closing: Option<(u64, bool)>,
    says: bool,
}

impl Connection {
    /// The client's side of a new connection.
    pub fn start(now: Instant) -> io::Result<Self> {
        // Section 7.2: at least eight bytes that no one can guess.
        let first = random::<16>()?.to_vec();
        let local = Parameters {
            delay: DELAY,
            idle: IDLE,
            data: 2 * WINDOW,
            own_stream: WINDOW,
            their_stream: WINDOW,
            one_way: WINDOW,
            // An HTTP/3 server opens no streams that go both ways (RFC 9114
            // section 6.1).
            both_ways: 0,
            ways: 100,
            ..Parameters::default()
        };
        let mut new = Self::new(now, false, Vec::new(), first.clone(), first, local);
        new.initial();
        Ok(new)
    }
    /// The server's side, which has a name and the token of a stateless reset
    /// for it, for a client with the name `theirs` that sent its first packet to
    /// `first`. `retry` is the ID that a Retry gave it since then, and
    /// `is_there` tells that the client has the address that it seems to have.
    pub(crate) fn serve(
        now: Instant,
        (own, token): (Vec<u8>, [u8; 16]),
        theirs: Vec<u8>,
        (first, retry): (Vec<u8>, Option<Vec<u8>>),
        is_there: bool,
        limits: &Limits,
    ) -> Self {
        /// The most streams there can be (section 4.6), and enough for a window.
        const MANY: u64 = 1 << 60;
        let (streams, window) = (limits.streams.min(MANY), limits.window.min(MANY));
        let all = streams.saturating_mul(window).min(2 * WINDOW);
        let local = Parameters {
            delay: DELAY,
            idle: limits.idle,
            largest: limits.largest,
            data: all.max(window),
            own_stream: window,
            their_stream: window,
            one_way: window,
            both_ways: streams,
            // HTTP/3 needs three, and a client can have others that mean
            // nothing (RFC 9114 section 6.2).
            ways: 10,
            ids: limits.ids,
            first: Some(first.clone()),
            token: Some(token),
            retry: retry.clone(),
            ..Parameters::default()
        };
        let mut new = Self::new(now, true, own, theirs, first, local);
        new.names[0].2 = token;
        new.validated = is_there;
        new.retry = retry;
        new.initial();
        new
    }
    /// Go to the next keys as soon as that is possible.
    #[cfg(any(test, feature = "fixture"))]
    pub fn change_keys(&mut self) {
        self.sealed = u64::from(u32::MAX);
    }
    fn new(
        now: Instant,
        server: bool,
        own: Vec<u8>,
        theirs: Vec<u8>,
        first: Vec<u8>,
        mut local: Parameters,
    ) -> Self {
        local.source = Some(own.clone());
        let (allowed, window) = ([local.both_ways, local.ways], local.data);
        let windows = (local.own_stream, local.data);
        Self {
            server,
            local,
            remote: None,
            spaces: Default::default(),
            names: vec![(0, own.clone(), [0; 16])],
            named: 1,
            gone: Vec::new(),
            own,
            way: None,
            came: (None, 0),
            to: None,
            since: None,
            tried: None,
            answers: VecDeque::new(),
            is_asked: false,
            theirs: Names {
                list: vec![(0, theirs, None)],
                retired: 0,
            },
            first,
            retry: None,
            token: Vec::new(),
            gift: Vec::new(),
            chosen: None,
            complete: false,
            confirmed: false,
            validated: false,
            counts: (0, 0),
            early: Vec::new(),
            ahead: None,
            turn: false,
            before: None,
            after: None,
            phase: (None, 0),
            sealed: 0,
            refused: 0,
            trip: Trip::default(),
            congestion: Congestion::new(SMALLEST),
            flying: 0,
            full: false,
            resume: None,
            tries: 0,
            path: Path::new(VecDeque::new()),
            active: now,
            asked: false,
            streams: BTreeMap::new(),
            ready: BTreeSet::new(),
            controls: BTreeSet::new(),
            opened: [0; 2],
            may_open: [0; 2],
            accepted: [0; 2],
            allowed,
            fresh: VecDeque::new(),
            news: BTreeSet::new(),
            sent: (0, 0),
            wrote: 0,
            served: 0,
            arrived: 0,
            window,
            windows,
            gaps: 0,
            over: None,
            closing: None,
            says: false,
        }
    }
    /// Take the keys for Initial packets, which come from where the client
    /// sends its first one.
    fn initial(&mut self) {
        let to = self.retry.as_ref().unwrap_or(&self.first);
        let (client, server) = Keys::initial(to);
        let keys = if self.server {
            (server, client)
        } else {
            (client, server)
        };
        self.space(Level::Initial).keys = Some(Box::new(keys));
    }
    fn space(&mut self, level: Level) -> &mut Space {
        &mut self.spaces[level as usize]
    }
    /// What this side says about itself, for its part of the handshake.
    pub fn parameters(&self) -> Vec<u8> {
        self.local.write()
    }
    /// What a client that comes back with early data remembers of them, and what so has to be as
    /// it was (section 7.4.1).
    pub fn terms(&self) -> Vec<u8> {
        let own = &self.local;
        let mut out = Vec::new();
        for value in [
            own.ids,
            own.data,
            own.own_stream,
            own.their_stream,
            own.one_way,
            own.both_ways,
            own.ways,
        ] {
            put(&mut out, value);
        }
        out
    }
    /// Whether the other side proved who it is, so that data can go out.
    pub fn complete(&self) -> bool {
        self.complete
    }
    /// Whether early data of the client counts already, though the handshake is not over. The
    /// client has shown where it is, by a token of an earlier connection or of a Retry: one that
    /// did not may write from an address that is not its own, and so has to wait.
    pub fn is_early(&self) -> bool {
        self.ahead.is_some() && self.validated && !self.complete
    }
    /// Whether nothing of the other side made sense yet.
    pub(crate) fn is_strange(&self) -> bool {
        self.chosen.is_none()
    }
    /// Where a client is, as far as it has shown. A packet from elsewhere can have a forged
    /// address, so until the client answers from there, it is where it was before (section 9.3).
    pub fn way(&self) -> Option<Way> {
        self.tried.as_ref().map_or(self.way, |own| own.before.way)
    }
    /// Where the last datagram of `send` goes, for a server.
    pub fn to(&self) -> Option<Way> {
        self.to
    }
    /// How many more connection IDs the other side can keep. It needs some to
    /// move on without being known by them (section 9.5).
    pub(crate) fn wants_names(&self) -> usize {
        const MOST: u64 = 4;
        let remote = self.remote.as_ref().filter(|_| self.confirmed);
        let most = remote.map_or(0, |remote| remote.ids.min(MOST)) as usize;
        most.saturating_sub(self.names.len())
    }
    /// Go by another connection ID too, which has this token.
    pub(crate) fn name_also(&mut self, id: Vec<u8>, token: [u8; 16]) {
        self.names.push((self.named, id, token));
        self.controls.insert(Control::Name(self.named));
        self.named += 1;
    }
    /// The connection IDs of this side.
    pub fn names(&self) -> impl Iterator<Item = &[u8]> {
        self.names.iter().map(|name| &name.1[..])
    }
    /// One that no longer counts.
    pub fn gone(&mut self) -> Option<Vec<u8>> {
        self.gone.pop()
    }
    /// Give the client a token for its next connection, once.
    pub(crate) fn give(&mut self, token: Vec<u8>) {
        self.gift = token;
        self.controls.insert(Control::Gift);
    }
    pub(crate) fn has_given(&self) -> bool {
        !self.gift.is_empty()
    }
    /// Why the connection ended, if it did.
    pub fn fault(&self) -> Option<Fault> {
        self.over
    }
    /// End the connection with a code of the protocol above, or with one of
    /// QUIC.
    pub fn close(&mut self, code: u64, application: bool) {
        if self.over.is_none() && self.closing.is_none() {
            self.closing = Some((code, application));
            self.says = true;
        }
    }
    fn fail(&mut self, fault: Fault) {
        if let Fault::Broken(code, _) = fault {
            self.close(code, false);
        }
        self.over.get_or_insert(fault);
    }

    /// The next bytes of the handshake, and their level.
    pub fn crypto(&mut self) -> Option<(Level, Vec<u8>)> {
        for level in [Level::Initial, Level::Handshake, Level::Application] {
            let space = self.space(level);
            if space.receive.readable() {
                let mut data = Vec::new();
                space.read += space.receive.read(&mut data) as u64;
                return Some((level, data));
            }
        }
        None
    }
    /// Do what the handshake wants.
    pub fn apply(&mut self, now: Instant, event: Event) {
        match event {
            Event::Send(level, data) => self.space(level).send.write(&data),
            Event::Keys(level, keys) => {
                if level == Level::Application {
                    self.after = Some(keys.1.next());
                }
                self.space(level).keys = Some(keys);
                self.catch_up(now);
            }
            Event::Early(keys) => {
                self.ahead = Some((keys, None));
                self.catch_up(now);
            }
            Event::Parameters(data) => {
                if let Err(fault) = self.agree(&data) {
                    self.fail(fault);
                }
            }
            Event::Done => {
                self.complete = true;
                if self.server {
                    self.controls.insert(Control::Done);
                    self.confirm();
                    // Some may still be on the way (RFC 9001 section 4.9.3).
                    let until = now + 3 * self.trip.patience();
                    if let Some(ahead) = &mut self.ahead {
                        ahead.1 = Some(until);
                    }
                    self.catch_up(now);
                }
            }
        }
    }
    /// Take the packets that came too early once more.
    fn catch_up(&mut self, now: Instant) {
        self.came.0 = self.way;
        for mut packet in std::mem::take(&mut self.early) {
            self.packets(now, &mut packet);
        }
    }
    /// The handshake failed, with this code.
    pub fn refuse(&mut self, code: u64) {
        self.fail(Fault::Broken(code, "the handshake failed"));
    }
    /// Take the transport parameters of the other side, and check the IDs
    /// that the handshake used (section 7.3).
    fn agree(&mut self, data: &[u8]) -> Result<(), Fault> {
        let new = Parameters::read(data, !self.server)?;
        let mut fits = new.source == self.chosen;
        if !self.server {
            fits &= new.first.as_ref() == Some(&self.first) && new.retry == self.retry;
        }
        if !fits {
            return Err(Fault::Broken(code::PARAMETER, "wrong connection IDs"));
        }
        if self.theirs.list[0].0 == 0 {
            self.theirs.list[0].2 = new.token;
        }
        self.sent.1 = new.data;
        self.may_open = [new.both_ways, new.ways];
        self.remote = Some(new);
        Ok(())
    }
    fn confirm(&mut self) {
        if self.confirmed {
            return;
        }
        (self.confirmed, self.validated) = (true, true);
        self.drop_keys(Level::Handshake);
        self.path.sizes = self.sizes();
    }
    /// The sizes of datagrams to try.
    fn sizes(&self) -> VecDeque<usize> {
        // Common sizes for Ethernet, for jumbo frames, and for a loopback
        // interface, each without the headers of IPv6 and UDP.
        let most = self.remote.as_ref().map_or(0, |r| r.largest) as usize;
        let sizes = [1452, 8952, 16336];
        sizes.into_iter().filter(|size| *size <= most).collect()
    }
    /// Forget a level that is over (RFC 9001 section 4.9).
    fn drop_keys(&mut self, level: Level) {
        let space = self.space(level);
        if space.keys.is_none() {
            return;
        }
        let old = std::mem::take(space);
        space.next = old.next;
        self.flying -= old.open.iter().map(|sent| sent.size).sum::<usize>();
        self.tries = 0;
    }

    /// Take a datagram that arrived the way that all do.
    pub fn receive(&mut self, now: Instant, datagram: &mut [u8]) {
        self.receive_by(now, datagram, self.way);
    }
    /// Take one that came this way.
    pub fn receive_by(&mut self, now: Instant, datagram: &mut [u8], way: Option<Way>) {
        if self.is_strange() {
            self.way = way;
        }
        if self.way == way {
            self.counts.0 += datagram.len();
        }
        if self.closing.is_some() {
            // Section 10.2.1: say it again, as the other side did not hear.
            self.says = true;
            return;
        }
        if self.over.is_some() {
            return;
        }
        (self.came, self.is_asked) = ((way, datagram.len()), false);
        self.packets(now, datagram);
    }
    fn packets(&mut self, now: Instant, datagram: &mut [u8]) {
        let mut rest = datagram;
        while !rest.is_empty() {
            match self.packet(now, rest) {
                Ok(Some(end)) => rest = &mut rest[end..],
                Ok(None) => return,
                Err(fault) => return self.fail(fault),
            }
        }
    }
    /// Take the first packet of a datagram, and return where it ends. What
    /// makes no sense is ignored, as anyone could have sent it.
    fn packet(&mut self, now: Instant, whole: &mut [u8]) -> Result<Option<usize>, Fault> {
        let Some(head) = Head::read(whole, self.own.len()) else {
            return Ok(None);
        };
        let (at, end) = (head.number, head.end);
        // A client that starts can know only the ID that the server was given.
        let is_own = self.names.iter().any(|name| name.1 == head.to);
        let known = is_own || self.server && head.to == self.first;
        let (level, is_ahead) = match head.kind {
            _ if !known => return Ok(None),
            Kind::Versions(list) => {
                let fresh = !self.server && self.chosen.is_none() && self.retry.is_none();
                if fresh && head.from == self.first {
                    let mut own = list.chunks_exact(4);
                    if !own.any(|version| version == VERSION.to_be_bytes()) {
                        return Err(Fault::Versions);
                    }
                }
                return Ok(None);
            }
            Kind::Retry(token, tag) => {
                let (from, token) = (head.from.to_vec(), token.to_vec());
                self.again(&whole[..whole.len() - tag.len()], from, token, tag);
                return Ok(None);
            }
            Kind::Unknown => return Ok(None),
            Kind::Early if !self.server => return Ok(Some(end)),
            Kind::Early => (Level::Application, true),
            Kind::Data(level, _) => (level, false),
        };
        if level != Level::Application || is_ahead {
            // Section 7.2: the first ID that the other side chose stays.
            let strange = self.chosen.as_deref().is_some_and(|id| id != head.from);
            if strange {
                return Ok(Some(end));
            }
        }
        let from =
            (self.chosen.is_none() && level != Level::Application).then(|| head.from.to_vec());
        let space = &self.spaces[level as usize];
        // A server that has the keys for the data of a client waits with them until it knows
        // that the client is who it says (RFC 9001 section 5.7).
        let has_keys = match is_ahead {
            true => self.ahead.is_some(),
            false => {
                let waits = self.server && level == Level::Application && !self.complete;
                space.keys.is_some() && !waits
            }
        };
        if !has_keys {
            // Keep a few packets that only came too early. A client sends what fits in its window
            // along with the end of the handshake, and would take the rest for lost.
            let most = if self.validated { 64 } else { 10 };
            let gone = match is_ahead {
                // With the keys of the handshake, it is settled that none come for these.
                true => self.confirmed || self.spaces[Level::Handshake as usize].keys.is_some(),
                false => level != Level::Application && (space.next > 0 || self.confirmed),
            };
            if level == Level::Application && !is_ahead && self.reset(whole) {
                return Err(Fault::Reset);
            }
            if !gone && self.early.len() < most {
                self.early.push(whole[..end].to_vec());
            }
            return Ok(Some(end));
        }
        let packet = &mut whole[..end];
        let opened = match is_ahead {
            true => self.open_ahead(now, packet, at),
            false => self.open(now, level, packet, at)?,
        };
        let Some((number, from_at, count)) = opened else {
            if level == Level::Application && !is_ahead && self.reset(whole) {
                return Err(Fault::Reset);
            }
            return Ok(Some(end));
        };
        // RFC 9000 sections 17.2 and 17.3.
        let reserved = if level == Level::Application && !is_ahead {
            0x18
        } else {
            0x0c
        };
        if packet[0] & reserved != 0 {
            return Err(Fault::Broken(code::PROTOCOL, "reserved bits are set"));
        }
        if let Some(from) = from {
            if !self.server {
                self.theirs.list[0].1.clone_from(&from);
            }
            self.chosen = Some(from);
        }
        if self.space(level).known(number) {
            return Ok(Some(end));
        }
        if self.server && level == Level::Handshake {
            self.validated = true;
            self.drop_keys(Level::Initial);
        }
        (self.active, self.asked) = (now, false);
        let payload = &packet[from_at..from_at + count];
        let probes = self.frames(now, (level, is_ahead), number, payload)?;
        let newest = self.space(level).newest.is_some_and(|new| new.0 == number);
        if self.server && self.confirmed && !probes && newest && self.came.0 != self.way {
            self.moved(now)?;
        }
        Ok(Some(end))
    }
    /// The client is at another address now, or seems to be (section 9.3).
    fn moved(&mut self, now: Instant) -> Result<(), Fault> {
        let (way, size) = self.came;
        let known = self.tried.as_ref().is_some_and(|own| own.before.way == way);
        if known {
            self.back();
            return Ok(());
        }
        let data = random::<8>();
        let data = data.map_err(|_| Fault::Broken(code::INTERNAL, "no random bytes"))?;
        let host = |way: Option<Way>| way.map(|way| (way.peer.ip(), way.local));
        let (trip, congestion, path) = match host(self.way) == host(way) {
            // Another port is another entry of a box in between, on the same way
            // (section 9.4).
            true => (
                self.trip.clone(),
                self.congestion.clone(),
                self.path.clone(),
            ),
            false => {
                let path = Path::new(self.sizes());
                (Trip::default(), Congestion::new(SMALLEST), path)
            }
        };
        let before = Before {
            way: std::mem::replace(&mut self.way, way),
            trip: std::mem::replace(&mut self.trip, trip),
            congestion: std::mem::replace(&mut self.congestion, congestion),
            path: std::mem::replace(&mut self.path, path),
        };
        // Only what is known for sure is worth going back to.
        let before = self.tried.take().map_or(before, |own| own.before);
        (self.validated, self.counts) = (false, (size, 0));
        self.since = Some(now);
        self.tried = Some(Tried {
            data,
            due: true,
            again: now + self.trip.patience(),
            until: now + 3 * self.trip.patience().max(Trip::default().patience()),
            before,
        });
        // Nobody on both ways is to know that this is one connection (section 9.5).
        if self.theirs.list.len() > 1 {
            let old = self.theirs.list.remove(0);
            self.controls.insert(Control::Retire(old.0));
        }
        Ok(())
    }
    /// The client is where it was before.
    fn back(&mut self) {
        if let Some(Tried { before, .. }) = self.tried.take() {
            self.way = before.way;
            self.trip = before.trip;
            self.congestion = before.congestion;
            self.path = before.path;
            self.validated = true;
        }
    }
    /// A Retry packet (section 17.2.5) starts the connection again, once.
    fn again(&mut self, packet: &[u8], from: Vec<u8>, token: Vec<u8>, tag: [u8; 16]) {
        let fresh = !self.server && self.chosen.is_none() && self.retry.is_none();
        // What a datagram needs besides the token. A longer one would leave no
        // room for the handshake.
        const ROOM: usize = 256;
        let good = !token.is_empty() && token.len() + ROOM <= SMALLEST;
        let fits = good && from != self.first;
        if !fresh || !fits || !same(&retry_tag(&self.first, packet), &tag) {
            return;
        }
        self.theirs.list[0].1.clone_from(&from);
        (self.retry, self.token) = (Some(from), token);
        self.initial();
        let space = self.space(Level::Initial);
        space.open.clear();
        space.send.restart();
        (self.flying, self.tries) = (0, 0);
    }
    /// Whether a packet that no key opens is a stateless reset (section 10.3).
    fn reset(&self, datagram: &[u8]) -> bool {
        const LEAST: usize = 21;
        let Some(token) = datagram.len().checked_sub(16) else {
            return false;
        };
        let mut tokens = self.theirs.list.iter().filter_map(|name| name.2);
        datagram.len() >= LEAST && tokens.any(|own| same(&own, &datagram[token..]))
    }
    /// Decrypt a packet. The result is its number, where its frames start, and
    /// how many bytes they have.
    fn open(
        &mut self,
        now: Instant,
        level: Level,
        packet: &mut [u8],
        at: usize,
    ) -> Result<Option<(u64, usize, usize)>, Fault> {
        let space = &self.spaces[level as usize];
        let Some(keys) = &space.keys else {
            return Ok(None);
        };
        let Some((short, size)) = reveal(packet, at, &keys.1) else {
            return Ok(None);
        };
        let number = whole_number(space.newest.map(|new| new.0), short, size);
        let (header, payload) = packet.split_at_mut(at + size);
        let mut other = level == Level::Application && (header[0] & 4 != 0) != self.turn;
        let mut theirs = &keys.1;
        if other {
            // Older packets use the keys of the phase before.
            let old = self.before.as_ref().filter(|(_, until)| now < *until);
            let old = old.filter(|_| self.phase.0.is_none_or(|first| number < first));
            theirs = match (old, &self.after) {
                (Some((old, _)), _) => {
                    other = false;
                    old
                }
                (None, Some(after)) => after,
                (None, None) => return Ok(None),
            };
        }
        let Ok(count) = theirs.open(number, header, payload) else {
            self.refused += 1;
            if self.refused > keys.1.limits().1 {
                return Err(Fault::Broken(code::AEAD_LIMIT, "too many forged packets"));
            }
            return Ok(None);
        };
        if other {
            self.update(now);
        }
        if level == Level::Application && (header[0] & 4 != 0) == self.turn {
            let first = self.phase.0.unwrap_or(u64::MAX);
            self.phase.0 = Some(first.min(number));
        }
        Ok(Some((number, at + size, count)))
    }
    /// The same for a packet with early data, whose number is one of those that come later.
    fn open_ahead(
        &mut self,
        now: Instant,
        packet: &mut [u8],
        at: usize,
    ) -> Option<(u64, usize, usize)> {
        let (keys, until) = self.ahead.as_ref()?;
        if until.is_some_and(|until| until < now) {
            self.ahead = None;
            return None;
        }
        let (short, size) = reveal(packet, at, keys)?;
        let newest = self.spaces[Level::Application as usize].newest;
        let number = whole_number(newest.map(|new| new.0), short, size);
        let (header, payload) = packet.split_at_mut(at + size);
        let count = keys.open(number, header, payload).ok()?;
        Some((number, at + size, count))
    }
    /// Go to the next keys (RFC 9001 section 6), because the other side did or
    /// because these protected enough packets.
    fn update(&mut self, now: Instant) {
        // Section 6.5: old packets can still come for a while.
        let until = now + 3 * self.trip.patience();
        let space = &mut self.spaces[Level::Application as usize];
        let (Some(keys), Some(after)) = (&mut space.keys, self.after.take()) else {
            return;
        };
        keys.0 = keys.0.next();
        self.after = Some(after.next());
        let before = std::mem::replace(&mut keys.1, after);
        self.before = Some((before, until));
        self.turn = !self.turn;
        self.phase = (None, space.next);
        self.sealed = 0;
    }

    /// Take the frames of a packet, and tell whether they only probe a way.
    fn frames(
        &mut self,
        now: Instant,
        (level, is_ahead): (Level, bool),
        number: u64,
        payload: &[u8],
    ) -> Result<bool, Fault> {
        let broken = |reason| Err(Fault::Broken(code::PROTOCOL, reason));
        let mut input = Input(payload);
        if input.is_empty() {
            return broken("a packet without frames");
        }
        let (mut eliciting, mut probes) = (false, true);
        while !input.is_empty() {
            let frame = Frame::read(&mut input)?;
            if level != Level::Application && !frame.early() || is_ahead && !frame.ahead() {
                return broken("a frame in the wrong packet");
            }
            eliciting |= frame.eliciting();
            probes &= frame.probing();
            self.frame(now, level, frame)?;
            if self.over.is_some() {
                return Ok(true);
            }
        }
        let hurry = level != Level::Application;
        if self.spaces[level as usize].keys.is_some() {
            self.space(level).arrived(number, eliciting, now, hurry);
        }
        Ok(probes)
    }
    fn frame(&mut self, now: Instant, level: Level, frame: Frame) -> Result<(), Fault> {
        let broken = |code, reason| Err(Fault::Broken(code, reason));
        match frame {
            Frame::Padding | Frame::Ping | Frame::Blocked => {}
            Frame::Token if self.server => {
                return broken(code::PROTOCOL, "a token from a client");
            }
            // This side starts every connection anew.
            Frame::Token => {}
            Frame::Ack {
                largest,
                delay,
                ranges,
            } => self.acknowledge(now, level, largest, delay, ranges)?,
            Frame::Crypto { offset, data } => {
                // More than TLS lets a message have.
                const MOST: u64 = 1 << 18;
                let space = self.space(level);
                if offset + data.len() as u64 > space.read + MOST {
                    return broken(code::CRYPTO_BUFFER, "too much of a handshake");
                }
                space.receive.add(offset, data, false)?;
                self.check_gaps()?;
            }
            Frame::Stream {
                stream,
                offset,
                data,
                fin,
            } => self.arrive(stream, offset, data, fin)?,
            Frame::Reset { stream, code, size } => self.abort(stream, code, size)?,
            Frame::Stop { stream, code } => {
                let unknown = self.outgoing(stream)?.is_none();
                if !unknown {
                    self.refuse_stream(stream, code);
                }
            }
            Frame::MaxData(limit) => self.sent.1 = self.sent.1.max(limit),
            Frame::MaxStreamData(id, limit) => {
                if let Some(stream) = self.outgoing(id)? {
                    stream.limit = stream.limit.max(limit);
                    let rank = stream.rank;
                    self.ready.insert((rank, id));
                }
            }
            Frame::StreamBlocked(id) => {
                self.incoming(id)?;
            }
            Frame::MaxStreams { both, count } => {
                let limit = &mut self.may_open[usize::from(!both)];
                *limit = count.max(*limit);
            }
            Frame::NewId {
                number,
                retired,
                id,
                token,
            } => self.name(number, retired, id, token)?,
            Frame::RetireId(number) => {
                if self.own.is_empty() || number >= self.named {
                    return broken(code::PROTOCOL, "retires an unknown connection ID");
                }
                let place = self.names.iter().position(|name| name.0 == number);
                if let Some(place) = place {
                    self.gone.push(self.names.remove(place).1);
                }
            }
            Frame::Challenge(data) => {
                // More at once than these get no answer.
                const MOST: usize = 4;
                if !std::mem::replace(&mut self.is_asked, true) {
                    if self.answers.len() == MOST {
                        self.answers.pop_front();
                    }
                    self.answers
                        .push_back((Vec::new(), self.came.0, self.came.1));
                }
                let last = self.answers.back_mut();
                if let Some((all, ..)) = last.filter(|own| own.0.len() < MOST) {
                    all.push(data);
                }
            }
            Frame::Response(data) => {
                if self.tried.take_if(|own| own.data == data).is_some() {
                    self.validated = true;
                }
            }
            Frame::Close { code, application } => {
                self.over = Some(Fault::Closed { code, application });
            }
            Frame::Done if self.server => {
                return broken(code::PROTOCOL, "a client confirms the handshake");
            }
            Frame::Done => self.confirm(),
        }
        Ok(())
    }
    /// Flow control counts bytes, and not what many small parts cost beside them.
    fn check_gaps(&self) -> Result<(), Fault> {
        let handshake = self.spaces.iter().map(|space| space.receive.gaps());
        if self.gaps + handshake.sum::<usize>() > GAPS {
            return Err(Fault::Broken(code::INTERNAL, "too many gaps in streams"));
        }
        Ok(())
    }
    /// Another connection ID of the other side (section 19.15).
    fn name(&mut self, number: u64, retired: u64, id: &[u8], token: [u8; 16]) -> Result<(), Fault> {
        let broken = |reason| Err(Fault::Broken(code::PROTOCOL, reason));
        let names = &mut self.theirs;
        if names.list[0].1.is_empty() {
            return broken("a connection ID that nothing needs");
        }
        let old = names.list.iter().find(|name| name.0 == number);
        if let Some(old) = old {
            if old.1 != id || number > 0 && old.2 != Some(token) {
                return broken("two connection IDs with one number");
            }
        } else if number < names.retired {
            self.controls.insert(Control::Retire(number));
        } else {
            names.list.push((number, id.to_vec(), Some(token)));
        }
        if retired > names.retired {
            names.retired = retired;
            for name in &names.list {
                if name.0 < retired {
                    self.controls.insert(Control::Retire(name.0));
                }
            }
            names.list.retain(|name| name.0 >= retired);
        }
        // Section 5.1.2: what waits to be retired has a limit too.
        const WAITING: usize = 50;
        let gone = |c: &&Control| matches!(c, Control::Retire(_));
        let waiting = self.controls.iter().filter(gone).count();
        if names.list.len() as u64 > self.local.ids || waiting > WAITING {
            return Err(Fault::Broken(code::ID_LIMIT, "too many connection IDs"));
        }
        Ok(())
    }

    /// Take an acknowledgment (RFC 9002 appendix A.7).
    fn acknowledge(
        &mut self,
        now: Instant,
        level: Level,
        largest: u64,
        delay: u64,
        ranges: &[u8],
    ) -> Result<(), Fault> {
        let space = &mut self.spaces[level as usize];
        if largest >= space.next {
            let reason = "acknowledges a packet that was never sent";
            return Err(Fault::Broken(code::PROTOCOL, reason));
        }
        space.acknowledged = space.acknowledged.max(Some(largest));
        let (mut arrived, mut found) = (Vec::new(), Vec::new());
        for (start, end) in acknowledged(largest, ranges)? {
            let from = space.open.partition_point(|sent| sent.number < start);
            let to = space.open.partition_point(|sent| sent.number <= end);
            arrived.extend(space.open.drain(from..to));
            let from = space.gone.partition_point(|own| own.0.number < start);
            let to = space.gone.partition_point(|own| own.0.number <= end);
            found.extend(space.gone.drain(from..to));
        }
        for (sent, _, cut) in found {
            if self.since.is_none_or(|since| sent.at >= since) {
                self.trip.wait_longer(sent.at, now);
                self.congestion.found(cut);
            }
            for item in sent.items {
                self.settle(level, item);
            }
        }
        if !self.server && level == Level::Handshake {
            self.validated = true;
        }
        let Some(newest) = arrived.iter().max_by_key(|sent| sent.number) else {
            return Ok(());
        };
        if newest.number == largest {
            let mut wait = Duration::ZERO;
            if let (Level::Application, Some(remote)) = (level, &self.remote) {
                let unit = 1 << remote.exponent;
                wait = Duration::from_micros(delay.saturating_mul(unit)).min(remote.delay);
            }
            if self.since.is_none_or(|since| newest.at >= since) {
                self.trip.sample(now - newest.at, wait, now);
                self.congestion.look(now - newest.at, newest.at, now);
            }
        }
        // RFC 9002 section 7.8: a window that is not full does not grow.
        let half = self.flying as f64 >= self.congestion.window / 2.0;
        let limited = self.full || half;
        for sent in arrived {
            self.flying -= sent.size;
            if self.since.is_none_or(|since| sent.at >= since) {
                self.congestion
                    .arrived(sent.size, sent.at, limited, now, &self.trip);
            }
            for item in sent.items {
                self.settle(level, item);
            }
        }
        self.losses(now, level);
        // Section 6.2.1: until the server has the address of this client, its
        // answers do not show that it can send all that it has to.
        if self.validated {
            self.tries = 0;
        }
        Ok(())
    }
    /// An item reached the other side.
    fn settle(&mut self, level: Level, item: Item) {
        match item {
            Item::Ack(largest) => self.space(level).forget(largest + 1),
            Item::Crypto(part) => self.space(level).send.acknowledge(part),
            Item::Stream(id, part) => {
                let stream = self.streams.get_mut(&id);
                if let Some(send) = stream.and_then(|stream| stream.send.as_mut()) {
                    send.acknowledge(part);
                }
                self.sweep(id);
            }
            Item::Control(Control::Reset(id)) => {
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.reset_known = true;
                }
                self.sweep(id);
            }
            Item::Control(_) => {}
            Item::Probe(size) => {
                self.path.trying = false;
                self.path.losses = 0;
                self.path.sizes.pop_front();
                self.path.size = self.path.size.max(size);
                self.congestion.packet = self.path.size as f64;
            }
        }
    }
    /// An item has to go again.
    fn repeat(&mut self, level: Level, item: &Item) {
        match item {
            Item::Ack(_) | Item::Probe(_) => {}
            Item::Crypto(part) => self.space(level).send.lose(*part),
            Item::Stream(id, part) => {
                if let Some(stream) = self.streams.get_mut(id) {
                    if let Some(send) = &mut stream.send {
                        send.lose(*part);
                        self.ready.insert((stream.rank, *id));
                    }
                }
            }
            Item::Control(Control::Ping) => {}
            Item::Control(control) => {
                self.controls.insert(*control);
            }
        }
    }
    /// Find the packets that got lost (RFC 9002 section 6.1).
    fn losses(&mut self, now: Instant, level: Level) {
        let (late, threshold) = (self.trip.lateness(), self.trip.threshold());
        let past = 3 * self.trip.patience();
        let space = &mut self.spaces[level as usize];
        while space.gone.front().is_some_and(|own| own.1 + past < now) {
            space.gone.pop_front();
        }
        space.late = None;
        let Some(largest) = space.acknowledged else {
            return;
        };
        let gone = |sent: &&Sent| {
            sent.number < largest && (largest - sent.number >= threshold || sent.at + late <= now)
        };
        let count = space.open.iter().take_while(gone).count();
        let lost: Vec<Sent> = space.open.drain(..count).collect();
        let next = space.open.front().filter(|sent| sent.number < largest);
        space.late = next.map(|sent| sent.at + late);
        // RFC 9002 section 7.6: the longest time in which nothing arrived.
        let delay = self.remote.as_ref().map_or(DELAY, |remote| remote.delay);
        let longest = 3 * (self.trip.patience() + delay);
        let mut run: Option<(u64, Instant)> = None;
        let mut collapsed = false;
        for sent in lost {
            self.flying -= sent.size;
            if let [Item::Probe(_)] = sent.items[..] {
                self.shrink();
                continue;
            }
            if self.since.is_none_or(|since| sent.at >= since) {
                self.congestion.lost(sent.at, now);
            }
            sent.items.iter().for_each(|item| self.repeat(level, item));
            run = match run {
                Some((last, start)) if last + 1 == sent.number => {
                    collapsed |= sent.at - start > longest;
                    Some((sent.number, start))
                }
                _ => {
                    let known = self.trip.first.is_some_and(|first| first < sent.at);
                    known.then_some((sent.number, sent.at))
                }
            };
            let cuts = self.congestion.cuts;
            self.space(level).gone.push_back((sent, now, cuts));
        }
        if collapsed {
            self.congestion.collapsed();
        }
    }
    /// A datagram that looked for a larger size did not arrive.
    fn shrink(&mut self) {
        const TIMES: u8 = 3;
        self.path.trying = false;
        self.path.losses += 1;
        if self.path.losses >= TIMES {
            self.path.sizes.clear();
        }
    }

    /// When the oldest packets without an answer go again, and their level
    /// (RFC 9002 section 6.2).
    fn patience(&self) -> Option<(Instant, Level)> {
        let times = 1 << self.tries.min(12);
        let base = self.trip.patience() * times;
        let mut first: Option<(Instant, Level)> = None;
        for level in [Level::Initial, Level::Handshake, Level::Application] {
            let space = &self.spaces[level as usize];
            let app = level == Level::Application;
            if space.open.is_empty() || app && !self.confirmed {
                continue;
            }
            let delay = self.remote.as_ref().filter(|_| app).map(|r| r.delay);
            let wait = base + delay.unwrap_or_default() * times;
            let time = space.elicited.map(|then| (then + wait, level));
            first = match (first, time) {
                (Some(one), Some(two)) => Some(if two.0 < one.0 { two } else { one }),
                (one, two) => one.or(two),
            };
        }
        if first.is_none() && !self.server && !self.validated {
            // Section 6.2.2.1: the server may not be able to go on alone.
            let level = if self.spaces[1].keys.is_some() {
                Level::Handshake
            } else {
                Level::Initial
            };
            let then = self.spaces.iter().filter_map(|space| space.elicited).max();
            return Some((then.unwrap_or(self.active) + base, level));
        }
        first
    }
    /// When the connection ends because nothing arrived (section 10.1).
    pub fn idle(&self) -> Instant {
        let theirs = self.remote.as_ref().map(|remote| remote.idle);
        let theirs = theirs.filter(|idle| !idle.is_zero()).unwrap_or(IDLE);
        self.active + self.local.idle.min(theirs).max(3 * self.trip.patience())
    }
    /// When this side asks for a sign of life, so that a slow answer does not
    /// end the connection.
    fn nudge(&self) -> Option<Instant> {
        // A client that has an answer to come can be as quiet as it likes.
        let waits = !self.server || self.streams.keys().any(|id| id & 2 == 0);
        let quiet = self.confirmed && waits && !self.asked && !self.is_held();
        quiet.then(|| self.active + (self.idle() - self.active) / 2)
    }
    /// When `tick` has something to do, or `send` has something to send.
    pub fn wake(&self) -> Option<Instant> {
        if self.over.is_some() || self.closing.is_some() {
            return None;
        }
        // What is due cannot go out before the client says more.
        let spaces = self.spaces.iter().filter(|_| !self.is_held());
        let times = spaces.flat_map(|space| [space.late, space.due]);
        let patience = self.patience().filter(|_| !self.is_held());
        let patience = patience.map(|(time, _)| time);
        let tried = self.tried.as_ref().map(|own| own.again.min(own.until));
        let more = [
            Some(self.idle()),
            self.nudge(),
            patience,
            self.resume,
            tried,
        ];
        times.chain(more).flatten().min()
    }
    /// Do what the time wants.
    pub fn tick(&mut self, now: Instant) {
        if self.over.is_some() || self.closing.is_some() {
            return;
        }
        if now >= self.idle() {
            self.over = Some(Fault::Idle);
            return;
        }
        if self.nudge().is_some_and(|time| now >= time) {
            self.controls.insert(Control::Ping);
            // It goes out even where the window has no room, or it would stay due.
            let space = self.space(Level::Application);
            space.probes = space.probes.max(1);
        }
        let wait = self.trip.patience();
        if self.tried.as_ref().is_some_and(|own| now >= own.until) {
            self.back();
        } else if let Some(tried) = self.tried.as_mut().filter(|own| now >= own.again) {
            (tried.due, tried.again) = (true, now + wait);
        }
        for level in [Level::Initial, Level::Handshake, Level::Application] {
            if self.space(level).late.is_some_and(|time| now >= time) {
                self.losses(now, level);
            }
        }
        // Who looks at this late finds that both times have passed.
        let stays = self.is_held();
        let Some((time, level)) = self.patience().filter(|_| !stays) else {
            return;
        };
        if now < time {
            return;
        }
        self.tries += 1;
        // The path may not carry the size that it did before.
        const TRIES: u32 = 3;
        if self.tries >= TRIES && self.path.size > SMALLEST {
            // Loss alone can look like that too, so the search begins again.
            self.path = Path::new(self.sizes());
            self.congestion.packet = SMALLEST as f64;
        }
        // The other side may not have the keys for this level any more, so the
        // last one goes along.
        let last = Level::Application;
        let also = level != last && !self.spaces[last as usize].open.is_empty();
        for level in [Some(level), also.then_some(last)].into_iter().flatten() {
            let space = self.space(level);
            space.probes = 2;
            // Section 6.2.4: send again what is without an answer the longest.
            let count = space.open.len().min(2);
            let open: Vec<Sent> = space.open.drain(..count).collect();
            for sent in &open {
                sent.items.iter().for_each(|item| self.repeat(level, item));
            }
            for sent in open.into_iter().rev() {
                self.space(level).open.push_front(sent);
            }
        }
    }
}
