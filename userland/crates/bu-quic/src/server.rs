//! What a server does with a client that has no connection yet, and the
//! connection IDs by which its workers find those that have one.
use crate::packet::{Draft, Head, Kind, VERSION};
use crate::wire::{code, put, Input};
use crate::{Connection, Limits, Way};
use bu_cipher::{aes::Aes, gcm::Gcm, hmac};
use bu_tls::quic::{random, retry_tag, Keys, Level};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::{Instant, SystemTime};

/// How many bytes the connection IDs of a server have.
pub const ID: usize = 16;

/// Connection IDs with the number of a worker in them, which nobody else can
/// read, so that nobody can tell two of one connection (RFC 9000 section 5.1).
pub struct Names(Aes);
impl Names {
    pub fn new(key: &[u8; 16]) -> Self {
        Self(Aes::new(key))
    }
    /// A new one for the worker with this number.
    pub fn make(&self, worker: u16) -> io::Result<[u8; ID]> {
        let mut block = [0; ID];
        block[..2].copy_from_slice(&worker.to_be_bytes());
        block[6..].copy_from_slice(&random::<10>()?);
        self.0.encrypt_block(&mut block);
        Ok(block)
    }
    /// The worker that one is for. None is an ID that somebody else made.
    pub fn worker(&self, id: &[u8]) -> Option<u16> {
        let mut block = [<[u8; ID]>::try_from(id).ok()?];
        self.0.decrypt_blocks(&mut block);
        let [first, second, 0, 0, 0, 0, ..] = block[0] else {
            return None;
        };
        Some(u16::from_be_bytes([first, second]))
    }
}

/// How long a client can take to come back with the token of a Retry, and how
/// long the token for another connection counts, in seconds.
const SOON: u64 = 30;
const LATER: u64 = 86400;

/// What a token of a client says.
#[derive(Debug, PartialEq)]
enum Token {
    /// It has its address, was sent to the first of these IDs by a Retry, and sent its first
    /// packet to the other one.
    Again(Vec<u8>, Vec<u8>),
    /// It had its address not long ago.
    Known,
    /// It comes too late, or from somewhere else.
    Stale,
    /// This is none of this server.
    Strange,
}
/// The secrets behind the tokens of a server. All its workers have the same.
pub struct Secrets {
    tokens: Gcm,
    resets: Vec<u8>,
}
impl Secrets {
    pub fn new(seed: &[u8]) -> Self {
        let key = |name: &[u8]| hmac(256, name, seed);
        Self {
            tokens: Gcm::new(Aes::new(&key(b"tokens"))),
            resets: key(b"resets"),
        }
    }
    /// The token of the stateless reset for a connection ID (section 10.3.2).
    pub fn reset(&self, id: &[u8]) -> [u8; 16] {
        let mut token = [0; 16];
        token.copy_from_slice(&hmac(256, &self.resets, id)[..16]);
        token
    }
    /// A token for the client at this address, for after a Retry if there are the
    /// IDs of that and of the first packet, or else for its next connection
    /// (section 8.1).
    fn token(
        &self,
        peer: SocketAddr,
        retry: Option<(&[u8; ID], &[u8])>,
        time: u64,
    ) -> io::Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let mut text = vec![u8::from(retry.is_some())];
        text.extend(time.to_be_bytes());
        text.extend(place(peer, retry.is_some()));
        if let Some((own, first)) = retry {
            text.extend(own);
            text.extend(first);
        }
        let tag = self.tokens.seal(&nonce, &[], &mut text);
        Ok([&nonce[..], &text, &tag].concat())
    }
    fn read(&self, token: &[u8], peer: SocketAddr, time: u64) -> Token {
        let parts = || {
            let (nonce, rest) = token.split_first_chunk::<12>()?;
            let (text, tag) = rest.split_last_chunk::<16>()?;
            let mut text = text.to_vec();
            let is_own = self.tokens.open(nonce, &[], &mut text, tag);
            let mut input = Input(&text);
            let (kind, then) = (input.byte()?, input.fixed(8)?);
            let is_at = |place: &[u8]| input.0.strip_prefix(place).map(<[u8]>::to_vec);
            is_own.then(|| (kind == 1, then, is_at(&place(peer, kind == 1))))
        };
        let Some((is_retry, then, first)) = parts() else {
            return Token::Strange;
        };
        let life = if is_retry { SOON } else { LATER };
        let is_good = time.checked_sub(then).is_some_and(|age| age < life);
        match (is_retry, first.filter(|_| is_good)) {
            (true, Some(ids)) if ids.len() >= ID => {
                let (own, first) = ids.split_at(ID);
                Token::Again(own.to_vec(), first.to_vec())
            }
            (true, _) => Token::Stale,
            (false, Some(_)) => Token::Known,
            // The client has to show its address again.
            (false, None) => Token::Strange,
        }
    }
}
/// An address as the tokens have it. Between two connections of a client the
/// port changes.
fn place(peer: SocketAddr, with_port: bool) -> Vec<u8> {
    let mut out = match peer.ip() {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    out.push(out.len() as u8);
    out.extend(peer.port().to_be_bytes().iter().filter(|_| with_port));
    out
}
fn time() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// What a server has for all of its clients.
pub struct Host {
    pub names: Names,
    pub secrets: Secrets,
    /// The number of this worker.
    pub worker: u16,
    /// Whether each client has to show its address before anything else.
    pub retries: bool,
    pub limits: Limits,
    /// The version that it speaks. A test can have another one.
    pub version: u32,
}
/// What the first datagram of a client leads to.
pub enum First {
    Reply(Vec<u8>),
    /// A connection, which has taken the datagram.
    Accept(Box<Connection>),
    Nothing,
}

/// Smaller ones are not for a client to begin with (section 14.1).
const LEAST: usize = 1200;

/// The connection ID that a datagram is for.
pub fn target(datagram: &[u8]) -> Option<&[u8]> {
    Some(Head::read(datagram, ID)?.to)
}
/// Whether it can begin a connection, or comes along with one that does.
pub fn begins(datagram: &[u8]) -> bool {
    let head = Head::read(datagram, ID);
    head.is_some_and(|head| {
        matches!(
            head.kind,
            Kind::Data(Level::Initial, _) | Kind::Early | Kind::Unknown
        )
    })
}
impl Host {
    /// One of a single worker, whose secrets everyone knows.
    #[cfg(any(test, feature = "fixture"))]
    pub fn for_tests() -> Self {
        Self {
            names: Names::new(b"no secret at all"),
            secrets: Secrets::new(b"no secret"),
            worker: 7,
            retries: false,
            limits: Limits {
                idle: std::time::Duration::from_secs(30),
                streams: 100,
                window: 10 << 20,
                ids: 2,
                largest: 65527,
            },
            version: VERSION,
        }
    }
    /// Take a datagram for which there is no connection.
    pub fn meet(&self, now: Instant, datagram: &mut [u8], way: Way) -> io::Result<First> {
        let size = datagram.len();
        let Some(head) = Head::read(datagram, ID) else {
            return Ok(First::Nothing);
        };
        let token = match head.kind {
            Kind::Data(Level::Application, _) => return self.farewell(head.to, size),
            Kind::Data(Level::Initial, token) if size >= LEAST => {
                if self.version != VERSION {
                    return Ok(First::Reply(self.versions(&head)));
                }
                token
            }
            Kind::Unknown if size >= LEAST => return Ok(First::Reply(self.versions(&head))),
            _ => return Ok(First::Nothing),
        };
        let known = match token {
            [] => Token::Strange,
            token => self.secrets.read(token, way.peer, time()),
        };
        // Section 7.2: enough that nobody guesses it.
        if head.to.len() < 8 && !matches!(known, Token::Again(..)) {
            return Ok(First::Nothing);
        }
        let mut is_there = true;
        let (own, first, retry) = match known {
            // The ID of the Retry stays the one of the server. A client that chose one itself
            // would get the token that resets the connection with that ID.
            Token::Again(own, first) if own == head.to => (own.clone(), first, Some(own)),
            Token::Again(..) | Token::Stale => {
                return Ok(First::Reply(refusal(&head, code::INVALID_TOKEN)))
            }
            Token::Strange if self.retries => return self.retry(&head, way.peer),
            _ => {
                is_there = known == Token::Known;
                let own = self.names.make(self.worker)?.to_vec();
                (own, head.to.to_vec(), None)
            }
        };
        let own = (own.clone(), self.secrets.reset(&own));
        let from = head.from.to_vec();
        let mut connection =
            Connection::serve(now, own, from, (first, retry), is_there, &self.limits);
        connection.receive_by(now, datagram, Some(way));
        // One that nobody could read may be left over from another connection.
        if connection.is_strange() {
            return Ok(First::Nothing);
        }
        Ok(First::Accept(Box::new(connection)))
    }
    /// Tell a client that comes with a datagram that no new one is welcome here any more.
    pub fn turn_away(&self, datagram: &[u8]) -> First {
        let head = Head::read(datagram, ID).filter(|_| datagram.len() >= LEAST);
        let head = head.filter(|head| matches!(head.kind, Kind::Data(Level::Initial, _)));
        head.map_or(First::Nothing, |head| {
            First::Reply(refusal(&head, code::CONNECTION_REFUSED))
        })
    }
    /// Give a connection what its client can still use, and tell its new names.
    pub fn tend(&self, connection: &mut Connection) -> io::Result<Vec<Vec<u8>>> {
        let mut made = Vec::new();
        for _ in 0..connection.wants_names() {
            let id = self.names.make(self.worker)?.to_vec();
            connection.name_also(id.clone(), self.secrets.reset(&id));
            made.push(id);
        }
        // The names come once the client has shown where it is.
        if let Some(way) = connection.way().filter(|_| !made.is_empty()) {
            if !connection.has_given() {
                connection.give(self.secrets.token(way.peer, None, time())?);
            }
        }
        Ok(made)
    }

    /// Send a client away once, to see that its address is its own (section
    /// 8.1.2).
    fn retry(&self, head: &Head, peer: SocketAddr) -> io::Result<First> {
        let mut out = long(0xf0, VERSION, head.from);
        let own = self.names.make(self.worker)?;
        out.push(ID as u8);
        out.extend(&own);
        out.extend(self.secrets.token(peer, Some((&own, head.to)), time())?);
        out.extend(retry_tag(head.to, &out));
        Ok(First::Reply(out))
    }
    /// Tell a client which version this side speaks (section 6).
    fn versions(&self, head: &Head) -> Vec<u8> {
        let mut out = long(0x80, 0, head.from);
        out.push(head.to.len() as u8);
        out.extend(head.to);
        // The first one is for clients that have to ignore what they do not
        // know (section 6.3).
        for version in [0x1a2a_3a4a, self.version] {
            out.extend(version.to_be_bytes());
        }
        out
    }
    /// A stateless reset, for a client whose connection is gone (section 10.3).
    fn farewell(&self, id: &[u8], size: usize) -> io::Result<First> {
        /// What looks like the smallest packet, and what is enough.
        const SIZES: (usize, usize) = (21, 43);
        // Two servers that reset each other come to an end this way.
        let size = (size - 1).min(SIZES.1);
        if size < SIZES.0 {
            return Ok(First::Nothing);
        }
        let mut out = random::<27>()?[..size - 16].to_vec();
        out[0] = 0x40 | out[0] & 0x3f;
        out.extend(self.secrets.reset(id));
        Ok(First::Reply(out))
    }
    /// The same for the first name of a connection.
    #[cfg(any(test, feature = "fixture"))]
    pub fn reset(&self, connection: &Connection) -> Vec<u8> {
        let id = connection.names().next().unwrap_or_default();
        match self.farewell(id, 100) {
            Ok(First::Reply(out)) => out,
            _ => Vec::new(),
        }
    }
}
/// The start of a packet with a long header, up to the ID of the server.
fn long(kind: u8, version: u32, to: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend(version.to_be_bytes());
    out.push(to.len() as u8);
    out.extend(to);
    out
}
/// The end of a connection that there never was.
fn refusal(head: &Head, code: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let ids = (head.from, head.to);
    let draft = Draft::begin(&mut out, Level::Initial, ids, &[], (0, None), false);
    out.push(28);
    put(&mut out, code);
    out.extend([0, 0]);
    draft.pad(&mut out, 0);
    draft.seal(&mut out, &Keys::initial(head.to).1);
    out
}

#[test]
fn names_have_a_worker() {
    let names = Names::new(b"0123456789abcdef");
    for worker in [0, 1, 700, u16::MAX] {
        let id = names.make(worker).unwrap();
        assert_eq!(names.worker(&id), Some(worker));
        assert_ne!(names.make(worker).unwrap(), id);
        assert_eq!(names.worker(&id[1..]), None);
    }
    assert_eq!(names.worker(&[5; ID]), None);
}

#[test]
fn tokens_have_an_end() {
    let secrets = Secrets::new(b"any");
    let [here, port, there] =
        ["192.0.2.1:5", "192.0.2.1:6", "192.0.2.2:5"].map(|text| text.parse().unwrap());
    let ids = (&[3; ID], &b"to this"[..]);
    let retry = secrets.token(here, Some(ids), 1000).unwrap();
    let read = |token: &[u8], peer, time| secrets.read(token, peer, time);
    let again = Token::Again(vec![3; ID], b"to this".into());
    assert_eq!(read(&retry, here, 1001), again);
    for (peer, time) in [(port, 1001), (there, 1001), (here, 1030), (here, 999)] {
        assert_eq!(read(&retry, peer, time), Token::Stale);
    }
    let later = secrets.token(here, None, 1000).unwrap();
    assert_eq!(read(&later, port, 80_000), Token::Known);
    assert_eq!(read(&later, there, 1001), Token::Strange);
    assert_eq!(read(&later, here, 90_000), Token::Strange);
    let mut other = later.clone();
    other[20] ^= 1;
    assert_eq!(read(&other, here, 1001), Token::Strange);
    let others = Secrets::new(b"other");
    assert_eq!(others.read(&retry, here, 1001), Token::Strange);
    assert_ne!(others.reset(b"id"), secrets.reset(b"id"));
}
