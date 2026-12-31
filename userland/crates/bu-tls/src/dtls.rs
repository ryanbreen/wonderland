//! DTLS 1.2 (RFC 6347): TLS 1.2 over datagrams, which can be lost, come twice, or come in another
//! order.
//!
//! The two handshakes are those of TLS. A `Stream` stands between one of them and the datagrams:
//! it takes and gives records of TLS, and on the other side it numbers, cuts, and repeats messages,
//! puts what comes into its order, and seals and opens the records, as only it knows their
//! numbers. DTLS 1.0 is not spoken.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    ops::Range,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

/// The largest datagram of a handshake, and the largest once several got no answer.
const ROOM: usize = 1200;
const SMALL: usize = 500;
/// What the headers of a record and of a message add, and the most that a cipher does.
const HEADERS: usize = 25;
/// The header of a record of TLS.
const HEADER: usize = 5;
const SEALED: usize = 96;
/// How far ahead of its turn a message can come, and how many records can come ahead of their keys.
const AHEAD: u16 = 16;
/// The longest message.
const MOST: usize = 1 << 17;
/// The time before the first repetition, each of which doubles it, and the longest (section
/// 4.2.4.1).
const FIRST: Duration = Duration::from_secs(1);
const LAST: Duration = Duration::from_secs(60);
/// After so many repetitions nobody answers.
const TRIES: u8 = 8;
/// A flight goes out again at most this often because the peer repeats its own.
const PAUSE: Duration = Duration::from_millis(100);
/// How long the peer can still ask for the last flight again: twice the longest time between two
/// repetitions (section 4.2.4). Nothing that it sends makes this longer.
const LINGER: Duration = LAST.saturating_mul(2);
/// The most datagrams that `Stream::attend` takes at once.
const TURN: usize = 64;
/// How many blocks of 16 bytes one key seals, as many as in 2^24 full records.
const WORN: u64 = 1 << 34;
/// The epoch of the only keys, as the front of the numbers of records.
const EPOCH: u64 = 1 << 48;

/// What carries the datagrams to one peer.
pub trait Carrier {
    /// Send one. One that the system has no room for may be lost.
    fn send(&mut self, datagram: &[u8]) -> io::Result<()>;
    /// Take the next one, and tell its size. The error is `WouldBlock` or `TimedOut` if none came
    /// for so long, and None waits without an end.
    fn receive(&mut self, buffer: &mut [u8], wait: Option<Duration>) -> io::Result<usize>;
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// What the handshake and the records tell each other.
#[derive(Clone, Default)]
pub struct Link(Arc<Mutex<Held>>);
#[derive(Default)]
struct Held {
    /// The version and the cookie of the ClientHello that counts, and its number, which that of
    /// ServerHello is as well.
    version: [u8; 2],
    cookie: Vec<u8>,
    first: u16,
    /// The keys for what goes out and for what comes in, once there are some.
    keys: Option<(Traffic, Traffic)>,
}
impl Link {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Keep these keys, and return what the handshake has in their place.
    pub(super) fn exchange(&self, tx: Traffic, rx: Traffic) -> (Traffic, Traffic) {
        let suite = tx.suite;
        self.held().keys = Some((tx.over_datagrams(), rx.over_datagrams()));
        (Traffic::bare(suite), Traffic::bare(suite))
    }
}
/// The messages of a handshake as its hashes and signatures have them: with DTLS, each as if it
/// had come in one piece (section 4.2.6).
pub(super) fn past<'a>(link: Option<&Link>, log: &'a [u8]) -> Cow<'a, [u8]> {
    let Some(link) = link else {
        return Cow::Borrowed(log);
    };
    let held = link.held();
    let mut out = Vec::with_capacity(log.len() + 256);
    // The next numbers of the client and of the server.
    let mut next = [held.first; 2];
    let (mut rest, mut is_answered, mut is_finished) = (log, false, false);
    while let Ok(Some(size)) = complete(rest) {
        let (own, tail) = rest.split_at(size);
        rest = tail;
        let (kind, body) = (own[0], &own[4..]);
        let from_client = match kind {
            1 | 15 | 16 => true,
            11 => is_answered,
            20 => !is_finished,
            _ => false,
        };
        is_answered |= kind == 14;
        is_finished |= kind == 20;
        let next = &mut next[usize::from(!from_client)];
        let body = match kind {
            1 => greeting(body, held.version, &held.cookie),
            2 => versioned(body, DATAGRAMS),
            _ => body.to_vec(),
        };
        out.extend(heading(kind, *next, body.len(), 0..body.len()));
        out.extend(body);
        *next = next.wrapping_add(1);
    }
    Cow::Owned(out)
}
/// The header of a piece of a message (section 4.2.2).
fn heading(kind: u8, number: u16, size: usize, piece: Range<usize>) -> Vec<u8> {
    let three = |n: usize| [(n >> 16) as u8, (n >> 8) as u8, n as u8];
    let mut out = vec![kind];
    out.extend(three(size));
    out.extend(number.to_be_bytes());
    out.extend(three(piece.start));
    out.extend(three(piece.len()));
    out
}
fn versioned(body: &[u8], version: [u8; 2]) -> Vec<u8> {
    let mut out = body.to_vec();
    if let Some(own) = out.first_chunk_mut() {
        *own = version;
    }
    out
}
/// A ClientHello of TLS with this version and this cookie, which follows the session (section
/// 4.2.1).
fn greeting(body: &[u8], version: [u8; 2], cookie: &[u8]) -> Vec<u8> {
    let mut out = versioned(body, version);
    let at = 35 + out.get(34).map_or(0, |size| usize::from(*size));
    let at = at.min(out.len());
    out.splice(at..at, sized(1, cookie));
    out
}
/// The front of a ClientHello of DTLS: its version, its random value, its session, and its cookie.
struct Front<'a> {
    version: [u8; 2],
    random: &'a [u8],
    session: &'a [u8],
    cookie: &'a [u8],
}
impl<'a> Front<'a> {
    fn read(body: &mut &'a [u8]) -> io::Result<Self> {
        let version = take(body, 2)?;
        Ok(Self {
            version: [version[0], version[1]],
            random: take(body, 32)?,
            session: vector(body, 1)?,
            cookie: vector(body, 1)?,
        })
    }
}
/// The version of TLS that one of DTLS stands for, whose numbers go down.
fn plain_version(version: [u8; 2]) -> [u8; 2] {
    match version {
        [0xfe, 0xff] => [3, 2],
        [0xfe, _] => [3, 3],
        _ => [3, 0],
    }
}

/// A record without keys.
fn clear(kind: u8, version: [u8; 2], number: u64, data: &[u8]) -> Vec<u8> {
    let mut out = vec![kind, version[0], version[1]];
    out.extend(number.to_be_bytes());
    out.extend(sized(2, data));
    out
}
/// Take the first record off a datagram: its kind, its epoch and number, and its data. What is not
/// one ends the datagram.
fn record<'a>(rest: &mut &'a [u8]) -> Option<(u8, u64, &'a [u8])> {
    let head = take(rest, 11).ok()?;
    let data = vector(rest, 2).ok()?;
    let number = head[3..].first_chunk()?;
    (head[1] == 0xfe).then(|| (head[0], u64::from_be_bytes(*number), data))
}
/// The header of a record of TLS.
fn header(kind: u8, size: usize) -> [u8; HEADER] {
    let [high, low] = (size as u16).to_be_bytes();
    [kind, 3, 3, high, low]
}
/// A piece of a message.
struct Piece<'a> {
    kind: u8,
    size: usize,
    number: u16,
    at: usize,
    data: &'a [u8],
}
impl<'a> Piece<'a> {
    fn read(rest: &mut &'a [u8]) -> io::Result<Self> {
        let kind = number(rest, 1)? as u8;
        let size = number(rest, 3)?;
        let own = Self {
            kind,
            size,
            number: number(rest, 2)? as u16,
            at: number(rest, 3)?,
            data: vector(rest, 3)?,
        };
        ensure(size <= MOST && own.at + own.data.len() <= size)?;
        Ok(own)
    }
}

/// What a server makes of the first datagram of somebody whom it does not know yet (section 4.2.1).
#[derive(Debug, PartialEq, Eq)]
pub enum Greeting {
    /// It can be reached where it says it is, so a connection can begin, with this same datagram.
    Known,
    /// It gets this, and has to come back with what is in it.
    Ask(Vec<u8>),
    /// It is nothing that a connection begins with.
    Other,
}
/// What a listener makes its cookies with. It keeps nothing about those who ask.
pub struct Cookies {
    key: [u8; 32],
    since: Instant,
}
impl Cookies {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            key: random()?,
            since: Instant::now(),
        })
    }
    fn cookie(&self, peer: SocketAddr, front: &Front<'_>, minute: u64) -> Vec<u8> {
        let mut text = minute.to_be_bytes().to_vec();
        match peer.ip() {
            IpAddr::V4(ip) => text.extend(sized(1, &ip.octets())),
            IpAddr::V6(ip) => text.extend(sized(1, &ip.octets())),
        }
        text.extend(peer.port().to_be_bytes());
        text.extend(front.version);
        text.extend(front.random);
        text.extend(front.session);
        hmac(256, &self.key, &text)
    }
    /// Look at a datagram of PEER, whose first record has to be the front of a ClientHello.
    pub fn judge(&self, peer: SocketAddr, datagram: &[u8]) -> Greeting {
        let read = || {
            let (kind, number, mut data) = record(&mut &datagram[..])?;
            let piece = Piece::read(&mut data).ok()?;
            let is_first = kind == 22 && number < EPOCH && piece.kind == 1 && piece.at == 0;
            let front = Front::read(&mut &piece.data[..]).ok()?;
            is_first.then_some((number, piece.number, front))
        };
        let Some((number, order, front)) = read() else {
            return Greeting::Other;
        };
        let minute = self.since.elapsed().as_secs() / 60;
        let mut good = [Some(minute), minute.checked_sub(1)].into_iter().flatten();
        if good.any(|minute| ct_eq(&self.cookie(peer, &front, minute), front.cookie)) {
            return Greeting::Known;
        }
        // It goes with the version of DTLS 1.0 for everybody, and with the numbers of what it
        // answers.
        let cookie = self.cookie(peer, &front, minute);
        let body = [&[0xfe, 0xff], &sized(1, &cookie)[..]].concat();
        let mut message = heading(3, 0, body.len(), 0..body.len());
        message[4..6].copy_from_slice(&order.to_be_bytes());
        message.extend(body);
        Greeting::Ask(clear(22, [0xfe, 0xff], number, &message))
    }
}

/// The numbers of the last records that opened (section 4.1.2.6).
#[derive(Default)]
struct Window {
    /// One more than the highest.
    top: u64,
    /// A bit for each of the 64 up to that, the last one lowest.
    seen: u64,
}
impl Window {
    fn is_new(&self, number: u64) -> bool {
        match self.top.checked_sub(number + 1) {
            None => true,
            Some(age) => age < 64 && self.seen >> age & 1 == 0,
        }
    }
    fn add(&mut self, number: u64) {
        match self.top.checked_sub(number + 1) {
            None => {
                let steps = number + 1 - self.top;
                self.seen = self.seen.checked_shl(steps.min(64) as u32).unwrap_or(0) | 1;
                self.top = number + 1;
            }
            Some(age) if age < 64 => self.seen |= 1 << age,
            Some(_) => {}
        }
    }
}

/// A message of which some pieces are here.
struct Part {
    kind: u8,
    data: Vec<u8>,
    has: Vec<bool>,
    left: usize,
}
/// What went out last, and goes out again until the peer answers.
enum Sent {
    Change,
    Message {
        kind: u8,
        number: u16,
        body: Vec<u8>,
        is_sealed: bool,
    },
}

/// The records of one connection. Nothing here waits or sends.
#[derive(Default)]
struct Layer {
    link: Link,
    serves: bool,
    /// What the handshake or its owner gives, in records of TLS, and the part of a message.
    given: Vec<u8>,
    /// A datagram that has gone out. The next one takes its place, which saves an allocation.
    spare: Vec<u8>,
    partial: Vec<u8>,
    /// Data that is sealed already, and goes out ahead of what was given.
    ready: Datagrams,
    /// The records of TLS for them, each from its place in the bytes.
    told: VecDeque<(Vec<u8>, usize)>,
    /// One that has been read, and gives its room to the next.
    empty: Vec<u8>,

    flight: Vec<Sent>,
    /// The ClientHello as TLS has it.
    hello: Vec<u8>,
    /// The number of the last message of the peer that the flight answers.
    answers: Option<u16>,
    next_out: u16,
    /// The numbers of the next records without keys and with them.
    counts: [u64; 2],
    is_sealed: bool,
    keys: Option<(Traffic, Traffic)>,
    /// The blocks that went through them.
    blocks: u64,

    /// Whether anything of the peer came.
    is_begun: bool,
    next_in: u16,
    parts: BTreeMap<u16, Part>,
    /// Records ahead of the keys, and data, or the end of it, ahead of the end of the handshake.
    early: Vec<(u8, u64, Vec<u8>)>,
    held: Vec<(u8, Vec<u8>)>,
    window: Window,
    /// Whether the peer finished the handshake.
    is_open: bool,
    /// Until when the peer may lack the last flight of this side, as far as anybody can tell.
    lacks: Option<Instant>,
    /// Whether the peer said its end.
    is_over: bool,
    /// How often a server asked for a cookie.
    asked: u8,

    due: Option<Instant>,
    wait: Duration,
    tries: u8,
    resent: Option<Instant>,
}
type Datagrams = Vec<Vec<u8>>;
impl Layer {
    fn new(serves: bool) -> Self {
        let link = Link::default();
        link.held().version = DATAGRAMS;
        Self {
            link,
            serves,
            ..Self::default()
        }
    }
    /// Seal a record, or not if there are no keys yet.
    fn sealed(&mut self, kind: u8, data: &[u8]) -> io::Result<Vec<u8>> {
        if !self.is_sealed {
            return Ok(self.clear(kind, DATAGRAMS, data));
        }
        self.fetch();
        let (tx, _) = self.keys.as_mut().ok_or_else(|| invalid("no keys"))?;
        self.blocks += data.len() as u64 / 16 + 2;
        ensure(self.blocks <= WORN && self.counts[1] < EPOCH)?;
        let out = tx.datagram(EPOCH | self.counts[1], kind, data, std::mem::take(&mut self.spare))?;
        self.counts[1] += 1;
        Ok(out)
    }
    fn clear(&mut self, kind: u8, version: [u8; 2], data: &[u8]) -> Vec<u8> {
        self.counts[0] += 1;
        clear(kind, version, (self.counts[0] - 1) % EPOCH, data)
    }
    fn fetch(&mut self) {
        if self.keys.is_none() {
            self.keys = self.link.held().keys.take();
        }
    }

    /// Turn what was given into datagrams. New messages are a flight, in place of the last one.
    fn send(&mut self, now: Instant) -> io::Result<Datagrams> {
        let mut given = std::mem::take(&mut self.given);
        let mut rest = &given[..];
        let mut out = std::mem::take(&mut self.ready);
        let mut flight = Vec::new();
        while !rest.is_empty() {
            let kind = take(&mut rest, 3)?[0];
            let data = vector(&mut rest, 2)?;
            match kind {
                20 => {
                    self.is_sealed = true;
                    flight.push(Sent::Change);
                }
                22 => {
                    self.partial.extend(data);
                    while let Some(size) = complete(&self.partial)? {
                        let whole: Vec<u8> = self.partial.drain(..size).collect();
                        flight.push(self.message(whole[0], &whole[4..]));
                    }
                }
                _ => out.push(self.sealed(kind, data)?),
            }
        }
        if !flight.is_empty() {
            // The last one of the server gets no answer.
            let is_last = self.serves && flight.iter().any(|own| matches!(own, Sent::Change));
            self.flight = flight;
            self.answers = self.is_begun.then(|| self.next_in.wrapping_sub(1));
            (self.tries, self.wait, self.resent) = (0, FIRST, None);
            self.due = (!is_last).then(|| now + FIRST);
            self.lacks = is_last.then(|| now + LINGER);
            out.splice(0..0, self.transmit()?);
        }
        given.clear();
        self.given = given;
        Ok(out)
    }
    fn message(&mut self, kind: u8, body: &[u8]) -> Sent {
        let number = self.next_out;
        self.next_out = number.wrapping_add(1);
        let body = match kind {
            1 => {
                self.hello = body.to_vec();
                let mut held = self.link.held();
                held.first = number;
                greeting(body, DATAGRAMS, &held.cookie)
            }
            2 => versioned(body, DATAGRAMS),
            _ => body.to_vec(),
        };
        Sent::Message {
            kind,
            number,
            body,
            is_sealed: self.is_sealed,
        }
    }
    /// The datagrams of the last flight, whose records get new numbers each time.
    fn transmit(&mut self) -> io::Result<Datagrams> {
        let room = if self.tries < 3 { ROOM } else { SMALL };
        let (mut out, mut packet) = (Vec::new(), Vec::new());
        let flight = std::mem::take(&mut self.flight);
        for sent in &flight {
            let Sent::Message {
                kind,
                number,
                body,
                is_sealed,
            } = sent
            else {
                packet.extend(self.clear(20, DATAGRAMS, &[1]));
                continue;
            };
            let more = HEADERS + if *is_sealed { SEALED } else { 0 };
            let mut at = 0;
            loop {
                let left = room.saturating_sub(packet.len() + more);
                if left < (body.len() - at).min(64) && !packet.is_empty() || left == 0 {
                    out.push(std::mem::take(&mut packet));
                    continue;
                }
                let end = body.len().min(at + left);
                let mut piece = heading(*kind, *number, body.len(), at..end);
                piece.extend(&body[at..end]);
                packet.extend(match *is_sealed {
                    true => self.sealed(22, &piece)?,
                    // A first message goes with the oldest version, for whoever knows only that.
                    false => {
                        let version = if *kind == 1 { [0xfe, 0xff] } else { DATAGRAMS };
                        self.clear(22, version, &piece)
                    }
                });
                at = end;
                if at == body.len() {
                    break;
                }
            }
        }
        out.push(packet);
        self.flight = flight;
        Ok(out)
    }
    /// Repeat the flight if its time is over.
    fn tick(&mut self, now: Instant) -> io::Result<Datagrams> {
        if self.due.is_none_or(|due| now < due) {
            return Ok(Vec::new());
        }
        self.tries += 1;
        if self.tries > TRIES {
            return Err(io::Error::new(ErrorKind::TimedOut, "nobody answers"));
        }
        self.wait = (self.wait * 2).min(LAST);
        self.due = Some(now + self.wait);
        self.transmit()
    }

    /// Take a datagram. What is wrong in it is passed over (section 4.1.2.7).
    fn receive(&mut self, datagram: &[u8], now: Instant) -> io::Result<Datagrams> {
        let mut out = Vec::new();
        let mut rest = datagram;
        while let Some((kind, count, data)) = record(&mut rest) {
            match count.checked_sub(EPOCH) {
                None if self.is_open => {}
                None => match kind {
                    // Whoever gives up before there are keys says so in the clear.
                    21 if data.len() == 2 => self.tell(21, data),
                    22 => out.extend(self.messages(data, count, now)?),
                    // The change of keys means nothing here, as the number of a record says it.
                    _ => {}
                },
                Some(number) if number < EPOCH => {
                    let mut own = std::mem::take(&mut self.empty);
                    own.clear();
                    own.extend([0; HEADER]);
                    own.extend(data);
                    out.extend(self.open(kind, number, own, now)?);
                }
                Some(_) => {}
            }
        }
        Ok(out)
    }
    /// Go on with what had to wait for keys, or for the end of the handshake.
    fn resume(&mut self, now: Instant) -> io::Result<Datagrams> {
        self.fetch();
        let mut out = Vec::new();
        if self.keys.is_some() {
            for (kind, number, data) in std::mem::take(&mut self.early) {
                out.extend(self.open(kind, number, data, now)?);
            }
        }
        if self.is_open {
            for (kind, data) in std::mem::take(&mut self.held) {
                self.tell(kind, &data);
            }
        }
        Ok(out)
    }
    /// Open a record, whose bytes stand behind room for a header of TLS.
    fn open(
        &mut self,
        kind: u8,
        number: u64,
        mut data: Vec<u8>,
        now: Instant,
    ) -> io::Result<Datagrams> {
        self.fetch();
        let Some((_, rx)) = &mut self.keys else {
            if self.early.len() < usize::from(AHEAD) {
                self.early.push((kind, number, data));
            }
            return Ok(Vec::new());
        };
        if !self.window.is_new(number) {
            return Ok(Vec::new());
        }
        let Ok(own) = rx.undone(EPOCH | number, kind, &mut data[HEADER..]) else {
            return Ok(Vec::new());
        };
        self.window.add(number);
        if kind != 22 {
            // Only whoever has the last flight goes on to this.
            self.lacks = None;
        }
        if kind == 23 && self.is_open && (1..=16384).contains(&own.len()) {
            // The header goes right in front of the text, which stays where it is.
            data.truncate(HEADER + own.end);
            data[own.start..own.start + HEADER].copy_from_slice(&header(23, own.len()));
            self.told.push_back((data, own.start));
            return Ok(Vec::new());
        }
        let data = &data[HEADER + own.start..HEADER + own.end];
        match kind {
            22 => return self.messages(data, EPOCH | number, now),
            21 if data.len() == 2 => {
                let ends = data[1] == 0;
                self.is_over |= ends || data[0] == 2;
                if ends && !self.is_open {
                    // The end of the data waits as they do.
                    self.held.truncate(AHEAD.into());
                    self.held.push((21, data.to_vec()));
                } else {
                    self.tell(21, data);
                }
            }
            23 if data.is_empty() => {}
            23 if self.is_open => self.tell(23, data),
            23 if self.held.len() < usize::from(AHEAD) => self.held.push((23, data.to_vec())),
            _ => {}
        }
        Ok(Vec::new())
    }
    fn tell(&mut self, kind: u8, data: &[u8]) {
        for part in data.chunks(16384) {
            self.told.push_back(([&header(kind, part.len()), part].concat(), 0));
        }
    }

    /// Take the pieces of a record.
    fn messages(&mut self, mut data: &[u8], count: u64, now: Instant) -> io::Result<Datagrams> {
        let is_sealed = count >= EPOCH;
        let mut out = Vec::new();
        while !data.is_empty() {
            let Ok(piece) = Piece::read(&mut data) else {
                break;
            };
            if !self.serves && !is_sealed && piece.kind == 3 {
                out.extend(self.asked_back(&piece, now)?);
                continue;
            }
            if self.serves && !self.is_begun {
                // The listener looked at the cookie of this one.
                if piece.kind != 1 || is_sealed {
                    continue;
                }
                self.is_begun = true;
                (self.next_in, self.next_out) = (piece.number, piece.number);
                self.link.held().first = piece.number;
                // Section 4.2.1: the answer has the number of the record that it answers.
                self.counts[0] = count;
            }
            let ahead = piece.number.wrapping_sub(self.next_in);
            if ahead >= 1 << 15 {
                // The peer repeats the end of its flight, so it did not get this side's.
                if self.answers == Some(piece.number) && self.is_again(now) {
                    out.extend(self.transmit()?);
                }
                continue;
            }
            if self.is_open {
                // Nobody gets a new handshake (RFC 5746 section 4.5), nor an answer each time.
                if piece.at == 0 && self.is_again(now) {
                    out.push(self.sealed(21, &[1, 100])?);
                }
                continue;
            }
            // Only the last message is sealed.
            if ahead < AHEAD && is_sealed == (piece.kind == 20) {
                self.add(&piece);
            }
        }
        while self
            .parts
            .get(&self.next_in)
            .is_some_and(|own| own.left == 0)
        {
            let Some(whole) = self.parts.remove(&self.next_in) else {
                break;
            };
            self.is_begun = true;
            self.next_in = self.next_in.wrapping_add(1);
            // It is there, so the rest is likely on its way.
            (self.tries, self.wait) = (0, FIRST);
            self.due = self.due.map(|_| now + FIRST);
            self.deliver(whole.kind, whole.data)?;
        }
        Ok(out)
    }
    fn is_again(&mut self, now: Instant) -> bool {
        let is_quiet = self.resent.is_none_or(|last| now >= last + PAUSE);
        if is_quiet {
            self.resent = Some(now);
        }
        is_quiet
    }
    fn add(&mut self, piece: &Piece<'_>) {
        let part = self.parts.entry(piece.number).or_insert_with(|| Part {
            kind: piece.kind,
            data: vec![0; piece.size],
            has: vec![false; piece.size],
            left: piece.size,
        });
        if part.kind != piece.kind || part.data.len() != piece.size {
            return;
        }
        for (at, byte) in (piece.at..).zip(piece.data) {
            if !std::mem::replace(&mut part.has[at], true) {
                part.data[at] = *byte;
                part.left -= 1;
            }
        }
    }
    fn deliver(&mut self, kind: u8, mut body: Vec<u8>) -> io::Result<()> {
        match kind {
            1 if self.serves => {
                let mut rest = &body[..];
                let front = Front::read(&mut rest)?;
                let mut whole = plain_version(front.version).to_vec();
                whole.extend(front.random);
                whole.extend(sized(1, front.session));
                whole.extend(rest);
                let mut held = self.link.held();
                (held.version, held.cookie) = (front.version, front.cookie.to_vec());
                drop(held);
                body = whole;
            }
            2 if !self.serves => {
                if let Some(version) = body.first_chunk_mut() {
                    *version = plain_version(*version);
                }
            }
            20 => {
                self.tell(20, &[1]);
                self.is_open = true;
                self.due = None;
            }
            _ => {}
        }
        self.tell(22, &message(kind, &body));
        Ok(())
    }
    /// A server wants to see the first message again, with its cookie.
    fn asked_back(&mut self, piece: &Piece<'_>, now: Instant) -> io::Result<Datagrams> {
        let mut body = piece.data;
        let cookie = take(&mut body, 2).and_then(|_| vector(&mut body, 1));
        let is_whole = piece.at == 0 && piece.data.len() == piece.size && body.is_empty();
        let Ok(cookie) = cookie else {
            return Ok(Vec::new());
        };
        // One that comes twice changes nothing.
        let is_known = self.link.held().cookie == cookie;
        if self.is_begun || !is_whole || is_known || self.asked >= 3 {
            return Ok(Vec::new());
        }
        self.asked += 1;
        self.link.held().cookie = cookie.to_vec();
        let hello = std::mem::take(&mut self.hello);
        self.next_in = self.next_out;
        self.flight = vec![self.message(1, &hello)];
        (self.tries, self.wait) = (0, FIRST);
        self.due = Some(now + FIRST);
        self.transmit()
    }
}

/// The records of TLS on one side, and datagrams on the other. A write goes out with `flush`.
pub struct Stream<C: Carrier> {
    carrier: C,
    layer: Layer,
    /// Whether reading waits, as it has to in a handshake, and until when at most.
    waits: bool,
    end: Option<Instant>,
    buffer: Vec<u8>,
}
/// The stream of a client, whose handshake may take as long as `limit`, or a few minutes, and what
/// `connect` needs beside it.
pub fn client<C: Carrier>(carrier: C, limit: Option<Duration>) -> (Stream<C>, Link) {
    let stream = Stream::new(carrier, false, limit);
    let link = stream.layer.link.clone();
    (stream, link)
}
/// Begin a connection through such a stream, with TLS 1.2 whatever the settings say.
pub fn connect<S: Read + Write>(
    stream: S,
    link: Link,
    host: &[u8],
    settings: &Settings<'_>,
) -> io::Result<Client<S>> {
    let settings = Settings {
        oldest: Version::Tls12,
        newest: Version::Tls12,
        session: None,
        tickets: false,
        early: None,
        ..*settings
    };
    wait::now(Client::start(stream, host, &settings, Some(link)))
}
/// Answer a client whom `Cookies::judge` knows, and whose datagram the carrier has first. The
/// server takes what the stream reads, and what it has to say goes back there. Its site must have
/// TLS 1.2, and takes no session up again.
pub fn accept<C: Carrier>(carrier: C, limit: Option<Duration>) -> (Stream<C>, server::Server) {
    let stream = Stream::new(carrier, true, limit);
    let link = stream.layer.link.clone();
    (stream, server::Server::over_datagrams(link))
}
impl<C: Carrier> Stream<C> {
    fn new(carrier: C, serves: bool, limit: Option<Duration>) -> Self {
        Self {
            end: limit.map(|limit| carrier.now() + limit),
            carrier,
            layer: Layer::new(serves),
            waits: true,
            buffer: vec![0; 1 << 16],
        }
    }
    pub fn get_ref(&self) -> &C {
        &self.carrier
    }
    /// From now on reading does not wait.
    pub fn go_on(&mut self) {
        self.waits = false;
    }
    /// For how long somebody still has to read or `attend`, because the peer may ask for the end of
    /// the handshake again.
    pub fn owes(&self) -> Option<Duration> {
        let left = self.layer.lacks?.saturating_duration_since(self.carrier.now());
        (!left.is_zero()).then_some(left)
    }
    /// Whether the peer said that no more data follows.
    pub fn is_over(&self) -> bool {
        self.layer.is_over
    }
    /// Take what came in place of a reader, without a wait, and forget the data. Tells whether the
    /// end of the handshake went out again to a peer that may still lack it.
    pub fn attend(&mut self) -> io::Result<bool> {
        let mut has_repeated = false;
        let ready = self.layer.resume(self.carrier.now())?;
        self.put(ready)?;
        for _ in 0..TURN {
            self.layer.told.clear();
            match self.carrier.receive(&mut self.buffer, Some(Duration::ZERO)) {
                Ok(size) => {
                    let ready = self.layer.receive(&self.buffer[..size], self.carrier.now())?;
                    has_repeated |= !ready.is_empty();
                    self.put(ready)?;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(has_repeated && self.owes().is_some())
    }
    /// Say once more that no more data follows. Nothing else repeats an alert that got lost.
    pub fn end_again(&mut self) -> io::Result<()> {
        self.write_all(&[&header(21, 2)[..], &[1, 0]].concat())?;
        self.flush()
    }
    fn put(&mut self, datagrams: Datagrams) -> io::Result<()> {
        for own in datagrams {
            self.carrier.send(&own)?;
            self.layer.spare = own;
        }
        Ok(())
    }
}
impl<C: Carrier> Read for Stream<C> {
    /// Read from one record at most, so that each datagram stays one.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some((own, at)) = self.layer.told.front_mut() {
                let size = (own.len() - *at).min(out.len());
                out[..size].copy_from_slice(&own[*at..*at + size]);
                *at += size;
                if *at == own.len() {
                    self.layer.empty = std::mem::take(own);
                    self.layer.told.pop_front();
                }
                return Ok(size);
            }
            let now = self.carrier.now();
            let mut ready = self.layer.resume(now)?;
            ready.extend(self.layer.tick(now)?);
            self.put(ready)?;
            if !self.layer.told.is_empty() {
                continue;
            }
            if self.waits && self.end.is_some_and(|end| now >= end) {
                return Err(io::Error::new(ErrorKind::TimedOut, "nobody answers"));
            }
            let until = [self.layer.due, self.end].into_iter().flatten().min();
            let wait = match self.waits {
                true => until.map(|until| until.saturating_duration_since(now)),
                false => Some(Duration::ZERO),
            };
            match self.carrier.receive(&mut self.buffer, wait) {
                Ok(size) => {
                    let now = self.carrier.now();
                    let ready = self.layer.receive(&self.buffer[..size], now)?;
                    self.put(ready)?;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if !self.waits {
                        return Err(ErrorKind::WouldBlock.into());
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}
impl<C: Carrier> Write for Stream<C> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // The data of a record can stay where it is, whether its header came before it or with it.
        let given = &self.layer.given;
        let text = if given.is_empty() {
            let parts = data.split_first_chunk();
            parts.and_then(|(head, text)| (*head == header(23, text.len())).then_some(text))
        } else {
            (given[..] == header(23, data.len())).then_some(data)
        };
        if let (true, Some(text)) = (self.layer.is_sealed, text) {
            self.layer.given.clear();
            let own = self.layer.sealed(23, text)?;
            self.layer.ready.push(own);
            return Ok(data.len());
        }
        self.layer.given.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let ready = self.layer.send(self.carrier.now())?;
        self.put(ready)
    }
}
