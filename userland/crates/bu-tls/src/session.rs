//! What a server and this client can take up again on another connection: a
//! ticket of TLS 1.3 (RFC 8446 sections 2.2 and 4.6.1), or a session of TLS
//! 1.2 (RFC 5246 section 7.3). The caller keeps them, and gives one back only
//! for the same server with the same settings, as it stands for the check of
//! the certificate.
use super::record::*;
use super::*;
use std::time::{Duration, Instant};

/// Section 4.6.1: no ticket counts for more than seven days.
const WEEK: u64 = 604_800;
/// The most bytes of early data that this client sends.
const EARLY: usize = 1 << 20;

#[derive(Clone)]
pub struct Session {
    pub(super) version: Version,
    pub(super) suite: Suite,
    pub(super) group: u16,
    /// The key that both sides share, or the master secret of TLS 1.2.
    pub(super) secret: Vec<u8>,
    /// The ticket, or the number of the session in TLS 1.2.
    pub(super) name: Vec<u8>,
    /// A ticket of TLS 1.2 (RFC 5077), if there is one. The number is that of its hash then, and
    /// a server that takes the ticket repeats it.
    pub(super) ticket: Vec<u8>,
    /// What the age of the ticket gets added.
    pub(super) mask: u32,
    pub(super) life: Duration,
    pub(super) since: Instant,
    /// How old it was then, if it comes from a file.
    pub(super) past: Duration,
    /// How many bytes the server takes ahead of the handshake.
    pub(super) early: usize,
    /// The master secret has the transcript in it (RFC 7627).
    pub(super) extended: bool,
    pub(super) protocol: Option<Vec<u8>>,
    pub(super) chain: Vec<Vec<u8>>,
}
/// A session with all that it takes to go on with it, for a file.
#[derive(Clone)]
pub struct Saved {
    pub version: Version,
    pub suite: u16,
    /// The group of the key exchange, or 0.
    pub group: u16,
    pub secret: Vec<u8>,
    /// The number of the session, or with a ticket SHA-256 of that.
    pub name: Vec<u8>,
    pub ticket: Vec<u8>,
    /// What the age of a ticket of TLS 1.3 gets added.
    pub mask: u32,
    pub life: Duration,
    pub age: Duration,
    /// How many bytes the server takes ahead of the handshake.
    pub early: usize,
    /// Whether the secret is bound to the whole handshake (RFC 7627).
    pub extended: bool,
    pub protocol: Option<Vec<u8>>,
    pub chain: Vec<Vec<u8>>,
}
impl Drop for Saved {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.secret);
    }
}
impl Session {
    pub fn saved(&self) -> Saved {
        let modern = self.version == Version::Tls13;
        let ticket = if modern { &self.name } else { &self.ticket };
        Saved {
            version: self.version,
            suite: self.suite.id,
            group: self.group,
            secret: self.secret.clone(),
            name: match modern {
                true => hash(256, &self.name),
                false => self.name.clone(),
            },
            ticket: ticket.clone(),
            mask: self.mask,
            life: self.life,
            age: self.elapsed(),
            early: self.early,
            extended: self.extended,
            protocol: self.protocol.clone(),
            chain: self.chain.clone(),
        }
    }
    /// None for one that no connection can go on with.
    pub fn restored(own: &Saved) -> Option<Self> {
        let modern = own.version == Version::Tls13;
        let mut suites = MODERN.iter().chain(&OLDER);
        let suite = suites.find(|suite| suite.id == own.suite)?;
        let size = if modern { suite.bits / 8 } else { 48 };
        if modern != MODERN.contains(suite) || own.secret.len() != size {
            return None;
        }
        let (name, ticket) = match modern {
            true => (own.ticket.clone(), Vec::new()),
            false if own.ticket.is_empty() => (own.name.clone(), Vec::new()),
            false => (hash(256, &own.ticket), own.ticket.clone()),
        };
        let most = if modern { 0xf000 } else { 32 };
        if name.is_empty() || name.len() > most || ticket.len() > 0xf000 {
            return None;
        }
        Some(Self {
            version: own.version,
            suite: suite.under(own.version)?,
            group: own.group,
            secret: own.secret.clone(),
            name,
            ticket,
            mask: own.mask,
            life: own.life.min(Duration::from_secs(WEEK)),
            since: Instant::now(),
            past: own.age,
            early: own.early.min(EARLY),
            extended: own.extended,
            protocol: own.protocol.clone(),
            chain: own.chain.clone(),
        })
    }
    /// How old it is.
    fn elapsed(&self) -> Duration {
        self.past.saturating_add(self.since.elapsed())
    }
    pub fn version(&self) -> Version {
        self.version
    }
    /// The protocol that the connections of this session speak, if any.
    pub fn protocol(&self) -> Option<&[u8]> {
        self.protocol.as_deref()
    }
    /// The certificates that the server showed when the session began.
    pub fn certificates(&self) -> &[Vec<u8>] {
        &self.chain
    }
    /// How many bytes the server takes ahead of the handshake.
    pub fn early(&self) -> usize {
        self.early
    }
    /// Whether the server has not said yet that it is too old.
    pub fn fresh(&self) -> bool {
        self.elapsed() < self.life
    }
    /// The age of the ticket in milliseconds, which others cannot read.
    pub(super) fn age(&self) -> u32 {
        (self.elapsed().as_millis() as u32).wrapping_add(self.mask)
    }
    /// Take the ticket of a NewSessionTicket of TLS 1.2 (RFC 5077 section 3.3). A server that
    /// has none after all sends an empty one.
    pub(super) fn keeps(&mut self, mut body: &[u8]) -> io::Result<()> {
        let life = number(&mut body, 4)? as u64;
        let ticket = vector(&mut body, 2)?;
        ensure(body.is_empty())?;
        if !ticket.is_empty() {
            self.name = hash(256, ticket);
            self.ticket = ticket.to_vec();
            if life > 0 {
                self.life = Duration::from_secs(life.min(WEEK));
            }
        }
        Ok(())
    }
    /// Read a NewSessionTicket. `make` gives the key that belongs to a nonce,
    /// and `base` has all but what the ticket tells. None for one without life.
    pub(super) fn ticket(
        mut body: &[u8],
        make: impl Fn(&[u8]) -> Vec<u8>,
        base: &Self,
    ) -> io::Result<Option<Self>> {
        let life = number(&mut body, 4)? as u64;
        let mask = number(&mut body, 4)? as u32;
        let nonce = vector(&mut body, 1)?;
        let name = vector(&mut body, 2)?;
        let mut extensions = vector(&mut body, 2)?;
        ensure(body.is_empty() && !name.is_empty())?;
        let mut early = 0;
        while !extensions.is_empty() {
            let kind = number(&mut extensions, 2)?;
            let mut value = vector(&mut extensions, 2)?;
            if kind == 42 {
                early = number(&mut value, 4)?.min(EARLY);
                ensure(value.is_empty())?;
            }
        }
        Ok((life > 0).then(|| Self {
            secret: make(nonce),
            name: name.to_vec(),
            mask,
            life: Duration::from_secs(life.min(WEEK)),
            since: Instant::now(),
            past: Duration::ZERO,
            early,
            ..base.clone()
        }))
    }
}

/// A part of what goes over the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// The five bytes that begin a record.
    Header,
    /// The type of a sealed record of TLS 1.3.
    Kind,
    /// A change_cipher_spec.
    Change,
    Alert,
    /// A whole handshake message.
    Message,
}
/// What the caller hears from a connection.
pub trait Watch: Send + Sync {
    /// The server lets a later connection take this one up again. With TLS 1.2,
    /// `Client::keep` is what tells it.
    fn session(&self, _session: Session) {}
    /// Something came or, with `out`, goes. Until the server chooses a version,
    /// it is the newest of those offered.
    fn piece(&self, _out: bool, _version: Version, _piece: Piece, _data: &[u8]) {}
    /// The end of TLS on a stream that the caller is done with is about to go
    /// out, or no longer is. Those below this stream hear it too.
    fn farewell(&self, _begins: bool) {}
}

/// The key of a ticket, for the binder and for early data (section 7.1).
pub(super) fn early(bits: usize, secret: &[u8]) -> Vec<u8> {
    hmac(bits, &vec![0; bits / 8], secret)
}
/// The extension that names a ticket, with room for the binder. It has to be
/// the last one (section 4.2.11).
pub(super) fn offer(session: &Session) -> Vec<u8> {
    let mut identity = sized(2, &session.name);
    identity.extend(session.age().to_be_bytes());
    let mut value = sized(2, &identity);
    value.extend(sized(2, &sized(1, &vec![0; session.suite.bits / 8])));
    extension(41, &value)
}
/// Fill in the binder of a ClientHello that ends with `offer`. It proves that
/// this client has the key, for the messages `before` and this one.
pub(super) fn bind(hello: &mut [u8], before: &[u8], bits: usize, secret: &[u8]) {
    let size = bits / 8;
    let end = hello.len() - size;
    let known = [before, &hello[..end - 3]].concat();
    let key = derive(bits, &early(bits, secret), b"res binder", &[]);
    let binder = finish(bits, &key, &known);
    hello[end..].copy_from_slice(&binder);
}

#[test]
fn a_binder_of_rfc_8448() {
    let hex = |s: &str| -> Vec<u8> {
        let digits = (0..s.len()).step_by(2);
        digits
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    // Section 4: the key of the ticket, and the binder of the hello with it.
    let master = hex("7df235f2031d2a051287d02b0241b0bfdaf86cc856231f2d5aba46c434ec196c");
    let secret = label(256, &master, b"resumption", &[0, 0], 32);
    let key = "4ecd0eb6ec3b4d87f5d6028f922ca4c5851a277fd41311c9e62d2c9492e1c4f3";
    assert_eq!(secret, hex(key));
    let mut hello = hex(concat!(
        "010001fc03031bc3ceb6bbe39cff938355b5a50adb6db21b7a6af649d7b4bc419d7876487d95000006130113",
        "031302010001cd0000000b0009000006736572766572ff01000100000a00140012001d001700180019010001",
        "01010201030104003300260024001d0020e4ffb68ac05f8d96c99da26698346c6be16482badddafe051a66b4",
        "f18d668f0b002a0000002b0003020304000d0020001e04030503060302030804080508060401050106010201",
        "0402050206020202002d00020101001c00024001001500570000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000002900dd00b800b22c035d829359ee5ff7af4ec900",
        "000000262a6494dc486d2c8a34cb33fa90bf1b0070ad3c498883c9367c09a2be785abc55cd226097a3a98211",
        "7283f82a03a143efd3ff5dd36d64e861be7fd61d2827db279cce145077d454a3664d4e6da4d29ee03725a6a4",
        "dafcd0fc67d2aea70529513e3da2677fa5906c5b3f7d8f92f228bda40dda721470f9fbf297b5aea617646fac",
        "5c03272e970727c621a79141ef5f7de6505e5bfbc388e93343694093934ae4d357fad6aacb",
    ));
    hello.extend(sized(2, &sized(1, &[0; 32])));
    bind(&mut hello, &[], 256, &secret);
    let binder = "3add4fb2d8fdf822a0ca3cf7678ef5e88dae990141c5924d57bb6fa31b9e5f9d";
    assert_eq!(hello[hello.len() - 32..], hex(binder));
}
