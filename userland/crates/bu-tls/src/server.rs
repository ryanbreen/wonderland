//! The server's side of TLS 1.3 (RFC 8446) and TLS 1.2 (RFC 5246), for a program that serves
//! many clients at once. Nothing here waits: `Server` takes the bytes that came, and has those
//! that are to go out.
//!
//! A site that names them takes TLS 1.1 and 1.0 too, and no other site goes below 1.2. No session is
//! renegotiated, and data counts before the handshake is over only where a site lets it (section 2.3). Over QUIC the messages are the same, and packets are in the place of records (RFC 9001).
mod asked;
mod caller;
mod old;
#[cfg(test)]
mod tests;

use super::exchange::{P256, USUAL};
use super::hello::{retried, PARAMETERS, RETRY};
use super::older::{finished, master};
use super::quic::{pair, Event, Level};
use super::*;
use asked::{Asked, Codes, Offered};
pub use caller::{Asks, Caller, Callers, Keeps};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, SystemTime},
};

/// Why a connection cannot go on: the alert that the client gets, or 0 for none, and what a
/// log says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure(pub u8, pub &'static str);
impl From<io::Error> for Failure {
    /// Whatever a message has that no message can have.
    fn from(_: io::Error) -> Self {
        Self(50, "bad message")
    }
}

/// Where the state of sessions is while no connection has it, for a server whose clients keep
/// only a name. Several processes can share one. No state is longer than 16 KB.
pub trait Sessions {
    fn put(&self, name: &[u8; 32], state: &[u8]);
    fn get(&self, name: &[u8]) -> Option<Vec<u8>>;
}
/// The keys of the tickets that clients keep, the present one first.
pub trait Keys {
    fn keys(&self) -> Vec<TicketKey>;
}

/// How far the age of a ticket that a client tells may be off for early data to count.
const OFF: u64 = 10_000;
/// Who knows which first messages came already, so that early data counts once (RFC 8446 section
/// 8.2).
pub trait Once {
    /// Note one, and tell whether nobody came with it within `AGAIN`. Who cannot tell says no.
    fn is_new(&self, name: &[u8; 32]) -> bool;
}
/// How long the same first message could count again.
pub const AGAIN: Duration = Duration::from_millis(2 * OFF);
/// What a site has to say about early data.
#[derive(Clone)]
pub struct Early {
    pub once: Rc<dyn Once>,
    /// What has to be as it was when the client got its ticket, such as the limits that it knows
    /// from then.
    pub terms: Vec<u8>,
}

/// The key that makes a ticket out of the state of a session, and its name.
#[derive(Clone)]
pub struct TicketKey {
    name: [u8; 16],
    key: [u8; 32],
}
impl Drop for TicketKey {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.key);
    }
}
impl TicketKey {
    /// What a ticket of this key begins with.
    pub fn name(&self) -> [u8; 16] {
        self.name
    }
    /// One that a file has, with 48 or 80 bytes, or one of 48 random bytes.
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let (name, rest) = bytes.split_first_chunk::<16>()?;
        let key = hmac(256, b"ticket", rest);
        matches!(bytes.len(), 48 | 80).then(|| Self {
            name: *name,
            key: key.try_into().unwrap_or_default(),
        })
    }
    fn cipher(&self) -> gcm::Gcm {
        gcm::Gcm::new(aes::Aes::new(&self.key))
    }
    fn seal(&self, state: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let mut out = [&self.name[..], &nonce, state].concat();
        let tag = self.cipher().seal(&nonce, &self.name, &mut out[28..]);
        out.extend(tag);
        Ok(out)
    }
    fn open(&self, ticket: &[u8]) -> Option<Vec<u8>> {
        let (nonce, rest) = ticket.strip_prefix(&self.name)?.split_first_chunk()?;
        let (state, tag) = rest.split_last_chunk::<16>()?;
        let mut state = state.to_vec();
        let is_good = self.cipher().open(nonce, &self.name, &mut state, tag);
        is_good.then_some(state)
    }
}

/// The modulus and the base of a PEM file with Diffie-Hellman parameters (RFC 2631 and PKCS #3).
/// Those with less than 2048 bits do not count, since nobody should take them.
pub fn field(file: &[u8]) -> Option<[Vec<u8>; 2]> {
    let blocks = bu_cipher::pem::blocks(file);
    let mut blocks = blocks.into_iter();
    let found = blocks.find(|(label, _)| label.ends_with(b"DH PARAMETERS"));
    let raw = found?.1?;
    let mut parts = bu_cipher::der::Der::sequence(&raw)?;
    let own = dh::Secret::new(parts.integer()?, parts.integer()?).ok()??;
    let field = own.field().map(<[u8]>::to_vec);
    (field[0].len() >= 256).then_some(field)
}

/// What an authority says about a certificate: an OCSPResponse in DER (RFC 6066 section 8), which
/// can change while the server runs.
#[derive(Default)]
pub struct Staple {
    /// It, and until when it holds, in seconds since 1970.
    answer: RefCell<Option<(Vec<u8>, u64)>>,
    /// Whether a client wanted one since somebody looked here, and the bell to ring then.
    is_wanted: Cell<bool>,
    bell: Rc<Cell<bool>>,
}
impl Staple {
    /// One that stays as it is.
    pub fn fixed(answer: Vec<u8>) -> Self {
        let own = Self::default();
        own.set(answer, u64::MAX);
        own
    }
    /// One that somebody looks after, who sees at the bell that clients want it.
    pub fn new(bell: Rc<Cell<bool>>) -> Self {
        Self {
            bell,
            ..Self::default()
        }
    }
    pub fn set(&self, answer: Vec<u8>, until: u64) {
        *self.answer.borrow_mut() = Some((answer, until));
    }
    /// Whether a client wanted it since the last time.
    pub fn was_wanted(&self) -> bool {
        self.is_wanted.take()
    }
    fn get(&self) -> Option<Vec<u8>> {
        self.is_wanted.set(true);
        self.bell.set(true);
        let answer = self.answer.borrow();
        let answer = answer.as_ref().filter(|(_, until)| *until > now());
        answer.map(|(answer, _)| answer.clone())
    }
}

/// How a server answers those who ask for it.
#[derive(Clone)]
pub struct Site {
    /// Its certificates and keys, of different kinds if there are several, and what an
    /// authority says about each.
    pub identities: Vec<(Rc<Identity>, Option<Rc<Staple>>)>,
    pub versions: Vec<Version>,
    /// The suites and the groups that it takes, as in `names`, the preferred one first.
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
    /// Whether its order of the suites counts, and not that of the client.
    pub prefers_own: bool,
    /// Whether ChaCha20 comes ahead in its own order for a client that has it first, which is one
    /// without help from its processor for AES.
    pub yields: bool,
    /// The modulus and the base for suites with DHE. Without one there are none.
    pub field: Option<[Vec<u8>; 2]>,
    /// The signature schemes that it signs with, and those that its clients may sign with, the
    /// preferred one first. None at all means those that this crate has.
    pub schemes: Vec<u16>,
    pub client_schemes: Vec<u16>,
    /// The protocols that it speaks, the preferred one first (RFC 7301).
    pub protocols: Vec<Vec<u8>>,
    /// How long a session can be taken up again, and by what: tickets, or names. A new client of
    /// TLS 1.3 gets so many, to have one for each of the connections that it opens next.
    pub life: Duration,
    pub count: u8,
    pub tickets: Option<Rc<dyn Keys>>,
    pub sessions: Option<Rc<dyn Sessions>>,
    /// Whether clients that come back may send data ahead of the handshake (section 2.3).
    pub early: Option<Early>,
    /// Whether a session of TLS 1.2 has a number even if nothing keeps it.
    pub has_numbers: bool,
    /// What its sessions belong to, so that another site does not take one up.
    id: Vec<u8>,
    kinds: Vec<Kind>,
    /// Whose clients it takes, if it asks for their certificates.
    callers: Option<Rc<Callers>>,
}
/// What the key of a certificate is good for. A client can name thousands of schemes, so nothing
/// reads the certificate for each of them.
#[derive(Clone)]
struct Kind {
    /// The schemes for TLS 1.2 and for TLS 1.3.
    schemes: [Vec<u16>; 2],
    /// Its curve, as `cert::group` has it.
    group: Option<u16>,
}
/// Who knows the sites.
pub trait Sites {
    /// The one with a name, as the client wrote it, or the one for clients that name none. None
    /// means that there is no such site.
    fn site(&self, name: Option<&[u8]>) -> Option<Rc<Site>>;
    /// The same site with its certificates, where they depend on the client. It is asked for with
    /// what is known so far, and only where the client does not go on with a session. None means
    /// that there are none.
    fn with_identities(&self, site: &Rc<Site>, _: &Agreed) -> Option<Rc<Site>> {
        Some(Rc::clone(site))
    }
}
const NO_IDENTITY: Failure = Failure(80, "no certificate for this client");
type Identities = Vec<(Rc<Identity>, Option<Rc<Staple>>)>;
fn kinds(identities: &Identities) -> Vec<Kind> {
    let kind = |(own, _): &(Rc<Identity>, _)| Kind {
        schemes: [false, true].map(|modern| own.schemes(modern)),
        group: cert::group(&own.chain),
    };
    identities.iter().map(kind).collect()
}
impl Site {
    /// One with both versions, and with all suites and groups that need nothing else.
    pub fn new(identities: Identities) -> Self {
        let chains = identities.iter().map(|(own, _)| own.chain.concat());
        let id = hash(256, &chains.collect::<Vec<_>>().concat());
        let suites = [Version::Tls13, Version::Tls12].map(names::usual);
        Self {
            kinds: kinds(&identities),
            identities,
            versions: vec![Version::Tls12, Version::Tls13],
            suites: suites.concat(),
            groups: USUAL.to_vec(),
            prefers_own: false,
            yields: false,
            field: None,
            schemes: Vec::new(),
            client_schemes: Vec::new(),
            protocols: Vec::new(),
            life: Duration::from_secs(300),
            count: 2,
            tickets: None,
            sessions: None,
            early: None,
            has_numbers: true,
            id,
            callers: None,
        }
    }
    /// Ask each client for its certificate. One that shows none goes on all the same, as does one
    /// whose certificate is worth nothing: `Agreed` has what to make of it.
    pub fn ask(&mut self, callers: Rc<Callers>) {
        self.id = hash(256, &[&self.id, callers.id()].concat());
        self.callers = Some(callers);
    }
    /// What the certificate that a client showed at another site is worth here, or nothing if this
    /// one asks for none.
    pub fn judge_again(&self, caller: &Caller) -> Option<Caller> {
        self.callers.as_ref()?.judge_again(caller).ok()
    }
    /// Say whose site this is. No other owner's site takes up a session of it, even one that is
    /// the same in all else.
    pub fn belong(&mut self, owner: &[u8]) {
        self.id = hash(256, &[&self.id, &hash(256, owner)[..]].concat());
    }
    fn has(&self, version: Version) -> bool {
        self.versions.contains(&version)
    }
    /// Whether one of its suites goes with a version before TLS 1.3.
    pub fn suits(&self, version: Version) -> bool {
        let mut own = OLDER.iter().filter(|suite| self.suites.contains(&suite.id));
        own.any(|suite| suite.under(version).is_some())
    }
    /// The suites of a version that both sides have, the one to try first ahead.
    fn suites(&self, version: Version, asked: Codes) -> Vec<Suite> {
        let all: &[Suite] = match version {
            Version::Tls13 => &MODERN,
            _ => &OLDER,
        };
        let suite = |id: u16| all.iter().find(|suite| suite.id == id)?.under(version);
        if self.prefers_own {
            let own = self.suites.iter().filter(|id| asked.has(**id));
            let mut own: Vec<_> = own.filter_map(|id| suite(*id)).collect();
            // A client can put numbers ahead that stand for nothing (RFC 8701).
            let first = asked.iter().find_map(|id| {
                let mut all = MODERN.iter().chain(&OLDER);
                all.find(|suite| suite.id == id)
            });
            let is_chacha = |suite: &Suite| suite.kind == record::Kind::ChaCha;
            if self.yields && first.is_some_and(is_chacha) {
                own.sort_by_key(|suite| !is_chacha(suite));
            }
            return own;
        }
        let own = asked.iter().filter(|id| self.suites.contains(id));
        own.filter_map(suite).collect()
    }
    /// The same one with other certificates, whose sessions stay those of this one.
    pub fn with(&self, identities: Identities) -> Self {
        Self {
            kinds: kinds(&identities),
            identities,
            ..self.clone()
        }
    }
    /// The certificate to show, and the scheme to sign with: the first one of the client's, or of
    /// its own if its order counts, that any of the keys can use, among those that fit.
    fn signer(
        &self,
        schemes: Codes,
        modern: bool,
        fits: impl Fn(u16, &Kind) -> bool,
    ) -> Option<Signer> {
        let can = |scheme: u16| {
            let can = |own: &Kind| {
                own.schemes[usize::from(modern)].contains(&scheme) && fits(scheme, own)
            };
            let place = self.kinds.iter().position(can)?;
            Some(Signer { place, scheme })
        };
        let own = match &self.schemes[..] {
            [] => &hello::SCHEMES,
            own => own,
        };
        match self.prefers_own {
            true => {
                let mut both = own.iter().copied().filter(|own| schemes.has(*own));
                both.find_map(can)
            }
            false => {
                let mut both = schemes.iter().filter(|scheme| own.contains(scheme));
                both.find_map(can)
            }
        }
    }
    /// A session of this site that may go on, from what the client has of it.
    fn past(&self, version: Version, state: Option<Vec<u8>>) -> Option<Past> {
        let mut past = Past::read(&state?)?;
        if let Some((own, callers)) = past.caller.as_mut().zip(self.callers.as_ref()) {
            Rc::make_mut(own).terms = Some(callers.terms());
        }
        let age = now().checked_sub(past.since)?;
        let fits = past.version == version && past.site == self.id;
        (fits && age < self.life.as_secs()).then_some(past)
    }
    /// What to keep of a session, or nothing if the client may not come back with it: because of
    /// what it showed, or because its certificate is so large that a ticket would not fit into the
    /// first message of a client.
    fn kept(&self, past: &Past) -> Option<Vec<u8>> {
        let callers = self.callers.as_ref();
        let may = callers.is_none_or(|own| own.keeps(past.caller.as_deref()));
        let state = past.state();
        (may && state.len() <= STATE).then_some(state)
    }
    fn unsealed(&self, ticket: &[u8]) -> Option<Vec<u8>> {
        let keys = self.tickets.as_ref()?.keys();
        keys.iter().find_map(|key| key.open(ticket))
    }
    /// A ticket, unless there are none.
    fn sealed(&self, state: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let keys = self.tickets.as_ref().map(|own| own.keys());
        let ticket = keys.and_then(|keys| Some(keys.first()?.seal(state)));
        ticket.transpose()
    }
    /// The seconds for which a client may keep a ticket (RFC 8446 section 4.6.1).
    fn seconds(&self) -> [u8; 4] {
        (self.life.as_secs().min(604_800) as u32).to_be_bytes()
    }
}
struct Signer {
    place: usize,
    scheme: u16,
}

fn time() -> Duration {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap_or_default()
}
fn now() -> u64 {
    time().as_secs()
}

/// The longest state of a session that is kept, in memory or in a ticket.
const STATE: usize = 1 << 14;

/// The state of a session that a client may take up again.
struct Past {
    version: Version,
    suite: Suite,
    /// The group of its key exchange, or 0.
    group: u16,
    /// Whether its secret has the transcript in it (RFC 7627).
    extended: bool,
    since: u64,
    site: Vec<u8>,
    caller: Option<Rc<Caller>>,
    ahead: Option<Ahead>,
    secret: Vec<u8>,
}
/// What a ticket has that lets its client send early data.
struct Ahead {
    /// When the client got it, in milliseconds, and what the age gets added.
    issued: u64,
    mask: u32,
    terms: [u8; 32],
}
impl Drop for Past {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.secret);
    }
}
impl Past {
    fn state(&self) -> Vec<u8> {
        let mut out = vec![
            old::mark(self.version) | u8::from(self.ahead.is_some()) << 1,
            u8::from(self.extended),
        ];
        out.extend(self.suite.id.to_be_bytes());
        out.extend(self.group.to_be_bytes());
        out.extend(self.since.to_be_bytes());
        out.extend(&self.site);
        let caller = self.caller.as_ref();
        out.push(caller.map_or(0, |own| own.verdict));
        out.extend(sized(3, caller.map_or(&[], |own| &own.certificate)));
        let issuers = caller.iter().flat_map(|own| &own.issuers);
        let issuers: Vec<u8> = issuers.flat_map(|own| sized(3, own)).collect();
        out.extend(sized(3, &issuers));
        if let Some(own) = &self.ahead {
            out.extend(own.issued.to_be_bytes());
            out.extend(own.mask.to_be_bytes());
            out.extend(own.terms);
        }
        out.extend(&self.secret);
        out
    }
    fn read(state: &[u8]) -> Option<Self> {
        let (head, rest) = state.split_first_chunk::<6>()?;
        let (since, rest) = rest.split_first_chunk()?;
        let (site, rest) = rest.split_at_checked(32)?;
        let (verdict, mut secret) = rest.split_first()?;
        let certificate = vector(&mut secret, 3).ok()?;
        let mut list = vector(&mut secret, 3).ok()?;
        let mut issuers = Vec::new();
        while !list.is_empty() {
            issuers.push(vector(&mut list, 3).ok()?.to_vec());
        }
        let ahead = if head[0] & 2 != 0 {
            let (issued, rest) = secret.split_first_chunk()?;
            let (mask, rest) = rest.split_first_chunk()?;
            let (terms, rest) = rest.split_first_chunk()?;
            secret = rest;
            Some(Ahead {
                issued: u64::from_be_bytes(*issued),
                mask: u32::from_be_bytes(*mask),
                terms: *terms,
            })
        } else {
            None
        };
        let caller = (!certificate.is_empty()).then(|| Caller {
            certificate: certificate.to_vec(),
            verdict: *verdict,
            issuers,
            refusal: None,
            terms: None,
        });
        let id = u16::from_be_bytes([head[2], head[3]]);
        let suite = MODERN.iter().chain(&OLDER).find(|own| own.id == id)?;
        let version = old::marked(head[0]);
        Some(Self {
            version,
            suite: suite.under(version)?,
            group: u16::from_be_bytes([head[4], head[5]]),
            extended: head[1] == 1,
            since: u64::from_be_bytes(*since),
            site: site.to_vec(),
            caller: caller.map(Rc::new),
            ahead,
            secret: secret.to_vec(),
        })
    }
}

/// What the two sides agreed on, and what the client asked for.
#[derive(Clone, Default)]
pub struct Agreed {
    pub version: Option<Version>,
    suite: u16,
    group: u16,
    pub is_resumed: bool,
    pub protocol: Option<Vec<u8>>,
    /// The name of the host that it wanted.
    pub name: Option<Vec<u8>>,
    /// The first of its suites and groups, by their numbers.
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
    /// The number of the session (RFC 5246 section 7.4.1.2). With TLS 1.3 it is one that only
    /// the server knows.
    pub session: Vec<u8>,
    /// The client, if it showed a certificate, now or when the session began.
    pub caller: Option<Rc<Caller>>,
    /// What draws keys for other protocols from the connection, with TLS 1.3.
    pub exporter: Option<Exporter>,
}
impl Agreed {
    /// The name of the suite, or nothing before there is one.
    pub fn suite(&self) -> Option<&'static str> {
        names::suite(self.suite)
    }
    /// The group of the key exchange, or 0 where there was none.
    pub fn group(&self) -> u16 {
        self.group
    }
}

/// How the client of TLS 1.2 tells its half.
enum Half {
    Curve(exchange::Secrets),
    Field(dh::Secret),
    /// With the key of this certificate.
    Rsa(Rc<Identity>),
}
/// A handshake of TLS 1.2 whose secret is still to come.
struct Exchange {
    site: Rc<Site>,
    suite: Suite,
    half: Half,
    /// The random values of the client and of the server.
    randoms: [[u8; 32]; 2],
    /// The version that the client offered, which its secret has in it.
    version: u16,
    extended: bool,
    outside: bool,
    has_ticket: bool,
}
/// What is left of a handshake of TLS 1.2 once there is a secret.
struct Older {
    site: Rc<Site>,
    past: Past,
    /// The keys of the server, which count from its Finished on, where it speaks last.
    tx: Option<Traffic>,
    has_ticket: bool,
}
/// What is left of a handshake of TLS 1.3 after the server's Finished.
struct Modern {
    site: Rc<Site>,
    schedule: Schedule,
    rx: Traffic,
    has_modes: bool,
    /// Whether the client sends data ahead.
    is_early: bool,
    /// When the client showed its certificate, if that was on an earlier connection.
    since: Option<u64>,
}

/// A session that a client takes up, with what it says about it.
struct Offer {
    /// The place on its list.
    place: u16,
    past: Past,
    /// The age of the ticket, as nobody else can read it.
    age: u32,
    /// Its proof that it has the key, which no other first message has.
    binder: [u8; 32],
}

/// What comes next from the client.
enum Phase {
    /// Its first message, or the second one after a retry with this group.
    Hello(Option<u16>),
    /// Early data over TLS, up to its end.
    Ahead(Box<Modern>),
    Key(Box<Exchange>),
    /// The certificate of the client, ahead of its half in TLS 1.2, and ahead of Finished in TLS
    /// 1.3. Then comes the proof that it has the key.
    OlderShown(Box<Exchange>),
    OlderProof(Box<Older>, Box<Traffic>),
    Shown(Box<Modern>),
    Proof(Box<Modern>),
    /// The change of keys of TLS 1.2, to these.
    Change(Box<Older>, Box<Traffic>),
    OlderFinished(Box<Older>),
    Finished(Box<Modern>),
    Open,
    /// Nothing. Either side ended the connection.
    Over,
}

/// How much of what a client sends ahead of the handshake is passed over, where it does not count.
const EARLY: usize = 1 << 17;
/// How much of it may count over TLS (section 4.2.10), and what a ticket says over QUIC, which has
/// limits of its own (RFC 9001 section 4.6.1).
const MOST: usize = 1 << 14;
const ANY: u32 = u32::MAX;
/// How many of its suites, and of its groups, stay for as long as the connection does.
const KEPT: usize = 512;
/// The largest first message.
const HELLO: usize = 1 << 17;
/// The largest message with the certificates of a client.
const CHAIN: usize = 1 << 17;
/// How much may wait to go out before a client that asks for new keys has to read.
const WAITING: usize = 1 << 16;
/// The most warnings, or changes of keys without a meaning, that a client can send.
const IDLE: u8 = 8;

/// What a connection over QUIC has in place of records.
struct Carrier {
    /// The transport parameters of this side.
    parameters: Vec<u8>,
    /// What of them early data depends on.
    terms: Vec<u8>,
    events: Vec<Event>,
    /// Whether it goes on with a client only if both speak a protocol, as it has to. A test can
    /// need a server that does not.
    needs_protocol: bool,
}

/// One connection.
pub struct Server {
    phase: Phase,
    carrier: Option<Box<Carrier>>,
    /// What it shares with the records of DTLS.
    link: Option<dtls::Link>,
    /// The part of a record that is here.
    raw: Vec<u8>,
    /// The part of a handshake message that is here.
    pending: Vec<u8>,
    log: Vec<u8>,
    /// The certificates that the client showed, until it proves that they are its own.
    chain: Vec<Vec<u8>>,
    rx: Option<Box<Traffic>>,
    tx: Option<Box<Traffic>>,
    /// The bytes that are still to be passed over if they do not open.
    skip: usize,
    /// How many bytes of early data came.
    ahead: usize,
    idle: u8,
    /// Whether the client said that no more data follows. It may still wait for some.
    is_done: bool,
    /// What goes to the client.
    pub out: Vec<u8>,
    /// What it sent.
    pub plain: Vec<u8>,
    pub agreed: Agreed,
}
impl Default for Server {
    fn default() -> Self {
        Self {
            phase: Phase::Hello(None),
            carrier: None,
            link: None,
            raw: Vec::new(),
            pending: Vec::new(),
            log: Vec::new(),
            chain: Vec::new(),
            rx: None,
            tx: None,
            skip: 0,
            ahead: 0,
            idle: 0,
            is_done: false,
            out: Vec::new(),
            plain: Vec::new(),
            agreed: Agreed::default(),
        }
    }
}

impl Server {
    /// One whose messages QUIC carries, with the transport parameters of this side. `read` takes
    /// what comes, and `take` and `send` are not for it. Early data counts only with a ticket that
    /// a client got under the same terms.
    pub fn over_quic(parameters: Vec<u8>, terms: Vec<u8>) -> Self {
        let events = Vec::new();
        Self {
            carrier: Some(Box::new(Carrier {
                parameters,
                terms,
                events,
                needs_protocol: true,
            })),
            ..Self::default()
        }
    }
    /// One whose records are those of DTLS, which go through a stream of `dtls`.
    pub(super) fn over_datagrams(link: dtls::Link) -> Self {
        Self {
            link: Some(link),
            ..Self::default()
        }
    }
    /// The messages so far, as the hashes of TLS 1.2 have them.
    fn past(&self) -> Cow<'_, [u8]> {
        dtls::past(self.link.as_ref(), &self.log)
    }
    /// The keys for what comes in and for what goes out in TLS 1.2.
    fn keys(&self, past: &Past, randoms: &[[u8; 32]; 2], outside: bool) -> (Traffic, Traffic) {
        let (rx, tx) = keys(past, randoms, outside);
        match &self.link {
            Some(link) => {
                let (tx, rx) = link.exchange(tx, rx);
                (rx, tx)
            }
            None => (rx, tx),
        }
    }
    /// Break the rule about the protocol.
    #[cfg(any(test, feature = "fixture"))]
    pub(super) fn go_on_without(&mut self) {
        if let Some(carrier) = &mut self.carrier {
            carrier.needs_protocol = false;
        }
    }
    /// Take the next bytes that QUIC has for a level, and say what is to be done.
    pub fn read(
        &mut self,
        level: Level,
        data: &[u8],
        sites: &dyn Sites,
    ) -> Result<Vec<Event>, Failure> {
        let now = match self.phase {
            Phase::Hello(_) => Level::Initial,
            Phase::Open => Level::Application,
            _ => Level::Handshake,
        };
        if level != now {
            return Err(Failure(10, "unexpected message"));
        }
        self.messages(data, sites)?;
        let events = self.carrier.as_mut().map(|own| &mut own.events);
        Ok(events.map(std::mem::take).unwrap_or_default())
    }
    /// Whether data can go out, because the handshake is over, or because early data came.
    pub fn is_open(&self) -> bool {
        self.is_done_greeting() || self.is_early()
    }
    fn is_done_greeting(&self) -> bool {
        matches!(self.phase, Phase::Open)
    }
    /// Whether the client sent data ahead, and the handshake is not over. Somebody who heard such a
    /// client can send the same data again, though not to this server.
    pub fn is_early(&self) -> bool {
        match &self.phase {
            Phase::Ahead(_) => true,
            Phase::Finished(own) => own.is_early,
            _ => false,
        }
    }
    /// Whether nothing more comes from the client.
    pub fn is_over(&self) -> bool {
        self.is_done || matches!(self.phase, Phase::Over)
    }
    /// Take what came. After a failure, the alert about it is the last that goes out.
    pub fn take(&mut self, bytes: &[u8], sites: &dyn Sites) -> Result<(), Failure> {
        let mut raw = std::mem::take(&mut self.raw);
        raw.extend(bytes);
        let mut at = 0;
        let result = loop {
            if self.is_over() {
                at = raw.len();
                break Ok(());
            }
            match self.record(&mut raw[at..], sites) {
                Ok(0) => break Ok(()),
                Ok(size) => at += size,
                Err(failure) => break Err(failure),
            }
        };
        if let Err(Failure(code, _)) = result {
            if code != 0 {
                let _ = self.alert(2, code);
            }
            self.end();
            return result;
        }
        if at == raw.len() && raw.capacity() > 1 << 15 {
            raw = Vec::new();
        } else {
            raw.drain(..at);
        }
        self.raw = raw;
        result
    }
    /// Give data to the client, in records of this size at most.
    pub fn send(&mut self, data: &[u8], size: usize) -> io::Result<()> {
        ensure(self.is_open())?;
        let size = size.clamp(1, 16384);
        self.out
            .reserve(data.len() + data.len().div_ceil(size) * 64);
        for part in data.chunks(size) {
            let modern = self.agreed.version == Some(Version::Tls13);
            let tx = self.tx.as_mut().ok_or_else(|| invalid("no keys"))?;
            if modern && tx.worn() {
                // The keys can change only once the handshake is over.
                ensure(matches!(self.phase, Phase::Open))?;
                tx.put(&mut self.out, 22, &message(24, &[0]))?;
                tx.update();
            }
            tx.put(&mut self.out, 23, part)?;
        }
        Ok(())
    }
    /// Say that no more data follows, and still take what comes.
    pub fn farewell(&mut self) {
        if self.is_open() {
            let _ = self.alert(1, 0);
        }
    }
    /// End the connection with an alert, for a client that the caller turns away.
    pub fn refuse(&mut self, code: u8) {
        let _ = self.alert(2, code);
        self.end();
    }
    /// Say that no more data follows (RFC 8446 section 6.1).
    pub fn close(&mut self) {
        if self.is_open() {
            let _ = self.alert(1, 0);
        }
        self.end();
    }
    fn end(&mut self) {
        self.phase = Phase::Over;
        (self.rx, self.tx) = (None, None);
        (self.raw, self.pending, self.log, self.chain) = Default::default();
    }
    fn alert(&mut self, level: u8, code: u8) -> io::Result<()> {
        match &mut self.tx {
            Some(tx) => tx.put(&mut self.out, 21, &[level, code]),
            None => {
                self.out.extend([21, 3, self.minor(), 0, 2, level, code]);
                Ok(())
            }
        }
    }

    /// Take the first record, and tell its size, or 0 if it is not whole.
    fn record(&mut self, raw: &mut [u8], sites: &dyn Sites) -> Result<usize, Failure> {
        if raw.first().is_some_and(|kind| !(20..=23).contains(kind))
            || raw.get(1).is_some_and(|major| *major != 3)
        {
            return Err(Failure(70, "wrong version number"));
        }
        let Some((header, rest)) = raw.split_first_chunk_mut::<5>() else {
            return Ok(0);
        };
        let size = usize::from(u16::from_be_bytes([header[3], header[4]]));
        let most = if self.rx.is_some() { 18432 } else { 16384 };
        if size > most {
            return Err(Failure(22, "packet length too long"));
        }
        let Some(data) = rest.get_mut(..size) else {
            return Ok(0);
        };
        if data.is_empty() {
            return Err(Failure(10, "empty record"));
        }
        let modern = self.agreed.version == Some(Version::Tls13);
        let kind = header[0];
        // Those in between want to see this in TLS 1.3, where it means nothing (appendix D.4).
        let is_fresh = matches!(self.phase, Phase::Hello(None));
        if kind == 20 && !is_fresh && modern && !self.is_done_greeting() {
            self.idle()?;
            return match data == [1] {
                true => Ok(5 + size),
                false => Err(Failure(10, "unexpected message")),
            };
        }
        if kind == 23 && self.rx.is_none() && self.skip > 0 {
            self.skip = self.skip.saturating_sub(size);
            return Ok(5 + size);
        }
        let Some(rx) = &mut self.rx else {
            match kind {
                20 => self.change(data)?,
                21 => self.warned(data)?,
                22 => self.messages(data, sites)?,
                _ => return Err(Failure(10, "unexpected message")),
            }
            return Ok(5 + size);
        };
        // A client that gives up before it has keys sends a plain alert.
        if modern && kind == 21 && size == 2 && !matches!(self.phase, Phase::Open) {
            self.warned(data)?;
            return Ok(5 + size);
        }
        if !rx.fits(header) {
            return Err(Failure(10, "unexpected message"));
        }
        let (kind, own) = match rx.opened(*header, data) {
            Ok(opened) => opened,
            Err(_) if self.skip > 0 => {
                rx.again();
                self.skip = self.skip.saturating_sub(size);
                return Ok(5 + size);
            }
            Err(_) => return Err(Failure(20, "decryption failed or bad record mac")),
        };
        if own.len() > 16384 {
            return Err(Failure(22, "data length too long"));
        }
        self.skip = 0;
        let data = &data[own];
        match kind {
            21 => self.warned(data)?,
            22 if data.is_empty() => return Err(Failure(10, "empty record")),
            22 => self.messages(data, sites)?,
            23 if self.pending.is_empty() => match self.phase {
                Phase::Open => self.plain.extend(data),
                Phase::Ahead(_) if self.ahead + data.len() <= MOST => {
                    self.ahead += data.len();
                    self.plain.extend(data);
                }
                Phase::Ahead(_) => return Err(Failure(10, "too much early data")),
                _ => return Err(Failure(10, "unexpected message")),
            },
            _ => return Err(Failure(10, "unexpected message")),
        }
        Ok(5 + size)
    }
    fn idle(&mut self) -> Result<(), Failure> {
        self.idle += 1;
        match self.idle > IDLE {
            true => Err(Failure(10, "too many warn alerts")),
            false => Ok(()),
        }
    }
    /// An alert of the client.
    fn warned(&mut self, data: &[u8]) -> Result<(), Failure> {
        let &[level, code] = data else {
            return Err(Failure(50, "bad alert"));
        };
        let modern = self.agreed.version == Some(Version::Tls13);
        match (level, code) {
            // This ends one direction, and the answer to what came before still goes out (section
            // 6.1).
            (_, 0) if self.is_open() => {
                self.is_done = true;
                (self.rx, self.pending) = (None, Vec::new());
                Ok(())
            }
            (_, 0) => {
                self.end();
                Ok(())
            }
            // user_canceled comes ahead of the end.
            (1, _) if !modern || code == 90 => self.idle(),
            _ => Err(Failure(0, names::alert(code))),
        }
    }
    /// Read handshake messages, of which a record can have several, or a part of one.
    fn messages(&mut self, data: &[u8], sites: &dyn Sites) -> Result<(), Failure> {
        self.pending.extend(data);
        while self.pending.len() >= 4 {
            let size = 4 + number(&mut &self.pending[1..], 3)?;
            let most = match self.phase {
                Phase::Hello(_) => HELLO,
                Phase::OlderShown(_) | Phase::Shown(_) => CHAIN,
                // Nothing that comes later is as long as this.
                _ => 4096,
            };
            if size > most {
                return Err(Failure(47, "excessive message size"));
            }
            if self.pending.len() < size {
                break;
            }
            let rest = self.pending.split_off(size);
            let whole = std::mem::replace(&mut self.pending, rest);
            self.message(whole, sites)?;
            if self.is_over() {
                break;
            }
        }
        Ok(())
    }
    /// A change of keys comes between two messages.
    fn is_between(&self) -> Result<(), Failure> {
        match self.pending.is_empty() {
            true => Ok(()),
            false => Err(Failure(10, "not on record boundary")),
        }
    }
    fn message(&mut self, whole: Vec<u8>, sites: &dyn Sites) -> Result<(), Failure> {
        let kind = whole[0];
        match std::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Hello(group) if kind == 1 => self.hello(whole, group, sites),
            // The end of early data (section 4.5).
            Phase::Ahead(mut own) if kind == 5 && whole.len() == 4 => {
                self.is_between()?;
                self.log.extend(whole);
                let suite = own.rx.suite;
                let keys = std::mem::replace(&mut own.schedule.client, blank(suite));
                self.rx = Some(Box::new(keys));
                self.phase = Phase::Finished(own);
                Ok(())
            }
            Phase::Key(own) if kind == 16 => self.key(*own, whole),
            Phase::OlderShown(own) if kind == 11 => {
                self.shown(&whole[4..], false)?;
                self.log.extend(whole);
                self.phase = Phase::Key(own);
                Ok(())
            }
            Phase::OlderProof(own, rx) if kind == 15 => self.older_proof(own, rx, whole),
            Phase::Shown(own) if kind == 11 => {
                self.shown(&whole[4..], true)?;
                self.log.extend(whole);
                self.phase = match self.chain.is_empty() {
                    true => Phase::Finished(own),
                    false => Phase::Proof(own),
                };
                Ok(())
            }
            Phase::Proof(own) if kind == 15 => {
                let bits = own.rx.suite.bits;
                let text = signed("client", bits, &self.log);
                self.proven(&own.site, &whole[4..], &text)?;
                self.log.extend(whole);
                self.phase = Phase::Finished(own);
                Ok(())
            }
            Phase::OlderFinished(own) if kind == 20 => self.older_finished(*own, whole),
            Phase::Finished(own) if kind == 20 => self.finished(*own, whole),
            // QUIC has its own way to change the keys (RFC 9001 section 6).
            Phase::Open
                if kind == 24
                    && self.agreed.version == Some(Version::Tls13)
                    && self.carrier.is_none() =>
            {
                self.phase = Phase::Open;
                self.new_keys(&whole[4..])
            }
            Phase::Open if kind == 1 => Err(Failure(40, "no renegotiation")),
            _ => Err(Failure(10, "unexpected message")),
        }
    }
    /// The client has new keys (section 4.6.3), and may want the server to have some too.
    fn new_keys(&mut self, body: &[u8]) -> Result<(), Failure> {
        self.is_between()?;
        if let Some(rx) = &mut self.rx {
            rx.update();
        }
        match body {
            [0] => Ok(()),
            [1] if self.out.len() > WAITING => Err(Failure(10, "too many key updates")),
            [1] => {
                if let Some(tx) = &mut self.tx {
                    tx.put(&mut self.out, 22, &message(24, &[0]))?;
                    tx.update();
                }
                Ok(())
            }
            _ => Err(Failure(47, "bad key update")),
        }
    }

    /// The certificates of the client, of which there may be none.
    fn shown(&mut self, body: &[u8], modern: bool) -> Result<(), Failure> {
        self.chain = match modern {
            true => Shown::modern(body, false)?,
            false => Shown::read(body, false, false)?,
        }
        .chain;
        match self.chain.first() {
            Some(own) if cert::leaf_key(own).is_none() => {
                Err(Failure(43, "unsupported certificate of the client"))
            }
            _ => Ok(()),
        }
    }
    /// The proof that the certificate of the client is its own, which signs this text.
    fn proven(&mut self, site: &Site, body: &[u8], text: &[u8]) -> Result<(), Failure> {
        let modern = self.agreed.version == Some(Version::Tls13);
        if self.agreed.version < Some(Version::Tls12) {
            old::proven(&self.chain, body, text)?;
            return self.judge(site);
        }
        let may = |scheme: &[u8; 2]| {
            let schemes = &site.client_schemes;
            schemes.is_empty() || schemes.contains(&u16::from_be_bytes(*scheme))
        };
        if !body.first_chunk().is_some_and(may) {
            return Err(Failure(47, "wrong signature type"));
        }
        caller::proven(&self.chain, body, modern, text)?;
        self.judge(site)
    }
    /// Say what the certificates are worth that are the client's own.
    fn judge(&mut self, site: &Site) -> Result<(), Failure> {
        if let Some(callers) = &site.callers {
            self.agreed.caller = Some(Rc::new(callers.judge(&self.chain)?));
        }
        self.chain = Vec::new();
        Ok(())
    }
    fn older_proof(
        &mut self,
        mut own: Box<Older>,
        rx: Box<Traffic>,
        whole: Vec<u8>,
    ) -> Result<(), Failure> {
        let log = std::mem::take(&mut self.log);
        let text = dtls::past(self.link.as_ref(), &log).into_owned();
        self.proven(&own.site, &whole[4..], &text)?;
        self.log = log;
        self.log.extend(whole);
        own.past.caller.clone_from(&self.agreed.caller);
        self.phase = Phase::Change(own, rx);
        Ok(())
    }

    /// Answer the first message.
    fn hello(
        &mut self,
        whole: Vec<u8>,
        retried: Option<u16>,
        sites: &dyn Sites,
    ) -> Result<(), Failure> {
        let asked = Asked::read(&whole[4..])?;
        self.is_between()?;
        self.agreed.name.clone_from(&asked.name);
        self.agreed.suites = asked.suites.iter().take(KEPT).collect();
        let groups = asked.groups.iter().flat_map(Codes::iter);
        self.agreed.groups = groups.take(KEPT).collect();
        let site = sites.site(asked.name.as_deref());
        let site = site.ok_or(Failure(112, "unrecognized name"))?;
        let version = old::version(&site, &asked, self.link.is_some());
        let version = version.ok_or(Failure(70, "unsupported protocol"))?;
        let modern = version == Version::Tls13;
        // RFC 7507: the client offers less than it could, since something kept the better one
        // from getting through.
        if site.versions.iter().any(|own| *own > version) && asked.suites.has(0x5600) {
            return Err(Failure(86, "inappropriate fallback"));
        }
        if retried.is_some() && !modern {
            return Err(Failure(47, "bad protocol version number"));
        }
        if let Some(carrier) = &self.carrier {
            // RFC 9001 sections 4.2, 8.1, and 8.2.
            if !modern {
                return Err(Failure(70, "unsupported protocol"));
            }
            if asked.parameters.is_none() {
                return Err(Failure(109, "missing quic transport parameters"));
            }
            let has_none = asked.protocols.is_none() || site.protocols.is_empty();
            if has_none && carrier.needs_protocol {
                return Err(Failure(120, "no application protocol"));
            }
        }
        self.agreed.protocol = match &asked.protocols {
            Some(theirs) if !site.protocols.is_empty() => {
                let mut own = site.protocols.iter();
                let found = own.find(|own| theirs.contains(&&own[..]));
                Some(
                    found
                        .ok_or(Failure(120, "no application protocol"))?
                        .clone(),
                )
            }
            _ => None,
        };
        match modern {
            true => self.modern(site, &asked, (&whole, retried), sites),
            false => self.older((site, version), &asked, &whole, sites),
        }
    }
    /// The extension with the protocol that goes on (RFC 7301).
    fn protocol(&self) -> Vec<u8> {
        let list = |name: &Vec<u8>| extension(16, &sized(2, &sized(1, name)));
        self.agreed.protocol.as_ref().map_or(Vec::new(), list)
    }
    fn say(&mut self, message: &[u8]) {
        if let Some(carrier) = &mut self.carrier {
            let event = Event::Send(Level::Initial, message.to_vec());
            return carrier.events.push(event);
        }
        for part in message.chunks(16384) {
            self.out.extend([22, 3, self.minor()]);
            self.out.extend(sized(2, part));
        }
    }
    /// The last byte of the version that a record in the clear has.
    fn minor(&self) -> u8 {
        self.agreed.version.unwrap_or_default().minor()
    }

    /// Answer with TLS 1.3 (section 4.1.1).
    fn modern(
        &mut self,
        mut site: Rc<Site>,
        asked: &Asked,
        (whole, retried): (&[u8], Option<u16>),
        sites: &dyn Sites,
    ) -> Result<(), Failure> {
        let first = self.agreed.version.replace(Version::Tls13);
        debug_assert!(first.is_none() || retried.is_some());
        if !asked.is_plain {
            return Err(Failure(47, "invalid compression algorithm"));
        }
        let mut suites = site.suites(Version::Tls13, asked.suites);
        // TLS_AES_128_CCM_8_SHA256 is not for QUIC (RFC 9001 section 5.3).
        suites.retain(|suite| self.carrier.is_none() || suite.id != 0x1305);
        let suite = *suites.first().ok_or(Failure(40, "no shared cipher"))?;
        if retried.is_some() && self.agreed.suite != suite.id {
            return Err(Failure(47, "wrong cipher returned"));
        }
        self.agreed.suite = suite.id;
        let missing = Failure(109, "missing extension");
        let (Some(groups), Some(shares)) = (asked.groups, &asked.shares) else {
            return Err(missing);
        };
        let common = site.groups.iter().filter(|group| groups.has(**group));
        let common: Vec<u16> = common.copied().filter(|own| names::usable(*own)).collect();
        let share = common.iter().find_map(|group| {
            let own = shares.iter().find(|(own, _)| own == group);
            own.filter(|_| retried.is_none_or(|asked| asked == *group))
        });
        let Some((group, peer)) = share else {
            if retried.is_some() {
                return Err(Failure(47, "bad key share"));
            }
            let group = common.first();
            let group = *group.ok_or(Failure(40, "no suitable key share"))?;
            return self.retry(suite, asked, whole, group);
        };
        let bad = |_| Failure(47, "bad key share");
        let (half, shared) = exchange::answer(*group, peer).map_err(bad)?;
        self.agreed.group = *group;
        self.log.extend(whole);
        let past = match (asked.offered, asked.modes) {
            (Some(_), None) => return Err(missing),
            (Some(offered), Some(true)) => self.offered(&site, suite, offered)?,
            _ => None,
        };
        self.agreed.is_resumed = past.is_some();
        self.agreed.caller = past.as_ref().and_then(|own| own.past.caller.clone());
        let known = past.as_ref().filter(|own| own.past.caller.is_some());
        let since = known.map(|own| own.past.since);
        let early = past
            .as_ref()
            .filter(|own| asked.early && retried.is_none() && self.takes_early(&site, suite, own));
        // Its keys come from the first message alone (section 7.1).
        let early = early.map(|own| {
            let key = session::early(suite.bits, &own.past.secret);
            Traffic::new(suite, derive(suite.bits, &key, b"c e traffic", &self.log))
        });
        self.agreed.session = random::<32>()?.to_vec();
        let signer = match past {
            Some(_) => None,
            None => {
                let schemes = asked.schemes.ok_or(missing)?;
                let whole = sites.with_identities(&site, &self.agreed);
                site = whole.ok_or(NO_IDENTITY)?;
                let own = site.signer(schemes, true, |_, _| true);
                Some(own.ok_or(Failure(40, "no suitable signature algorithm"))?)
            }
        };

        let mut ext = extension(43, &[3, 4]);
        ext.extend(extension(51, &extension(*group, &half)));
        if let Some(own) = &past {
            ext.extend(extension(41, &own.place.to_be_bytes()));
        }
        let reply = reply(&random()?, asked.session, suite, &ext);
        self.say(&reply);
        self.log.extend(reply);
        if retried.is_none() && self.carrier.is_none() {
            self.out.extend(CHANGE);
        }
        let secret = past.as_ref().map(|own| &own.past.secret[..]);
        let mut schedule = Schedule::new(suite, secret, &shared, &self.log);
        let start = self.log.len();
        let mut ext = Vec::new();
        if asked.name.is_some() && past.is_none() {
            ext.extend(extension(0, &[]));
        }
        ext.extend(self.protocol());
        if early.is_some() {
            ext.extend(extension(42, &[]));
        }
        if let Some(carrier) = &self.carrier {
            ext.extend(extension(PARAMETERS, &carrier.parameters));
        }
        self.log.extend(message(8, &sized(2, &ext)));
        let callers = site.callers.as_ref().filter(|_| signer.is_some());
        let asks = callers.map(|own| {
            let asks = own.request(Version::Tls13, &site.client_schemes);
            self.log.extend(asks);
        });
        if let Some(Signer { place, scheme }) = signer {
            let (own, staple) = &site.identities[place];
            // The status is that of the first one.
            let staple = staple.as_ref().filter(|_| asked.wants_status);
            let staple = staple.and_then(|own| own.get());
            let mut staple = staple.map_or(Vec::new(), |own| extension(5, &status(&own)));
            let mut chain = Vec::new();
            for raw in &own.chain {
                chain.extend(sized(3, raw));
                chain.extend(sized(2, &std::mem::take(&mut staple)));
            }
            let body = [&[0], &sized(3, &chain)[..]].concat();
            self.log.extend(message(11, &body));
            let text = signed("server", suite.bits, &self.log);
            let bad = |_| Failure(80, "no signature");
            let signature = own.sign(scheme, &text).map_err(bad)?;
            self.log.extend(message(15, &extension(scheme, &signature)));
        }
        let end = schedule.server.finished(&self.log);
        self.log.extend(message(20, &end));
        if let Some(carrier) = &mut self.carrier {
            let theirs = asked.parameters.unwrap_or_default().to_vec();
            carrier.events.push(Event::Parameters(theirs));
            // With the next keys the connection knows whether early data counts.
            let early = early.as_ref().map(quic::keys).map(Box::new);
            carrier.events.extend(early.map(Event::Early));
            carrier.events.extend([
                pair(Level::Handshake, &schedule.server, &schedule.client),
                Event::Send(Level::Handshake, self.log[start..].to_vec()),
            ]);
        } else {
            for part in self.log[start..].chunks(16384) {
                schedule.server.put(&mut self.out, 22, part)?;
            }
        }
        let (rx, tx) = schedule.application(&self.log);
        self.agreed.exporter = Some(Exporter::new(&schedule, &self.log));
        let (is_early, mut is_ahead) = (early.is_some(), false);
        self.rx = Some(Box::new(match (early, &mut self.carrier) {
            // Over QUIC no message ends it (RFC 9001 section 8.3), and the packets say which keys
            // they have.
            (Some(_), Some(carrier)) => {
                let keys = pair(Level::Application, &tx, &rx);
                carrier.events.push(keys);
                std::mem::replace(&mut schedule.client, blank(suite))
            }
            (Some(early), None) => {
                is_ahead = true;
                early
            }
            (None, _) => std::mem::replace(&mut schedule.client, blank(suite)),
        }));
        self.tx = Some(Box::new(tx));
        if asked.early && !is_early {
            self.skip = EARLY;
        }
        let next = Box::new(Modern {
            site,
            schedule,
            rx,
            has_modes: asked.modes == Some(true),
            is_early,
            since,
        });
        self.phase = match asks {
            Some(()) => Phase::Shown(next),
            None if is_ahead => Phase::Ahead(next),
            None => Phase::Finished(next),
        };
        Ok(())
    }
    /// What the early data of a client depends on besides its session (sections 4.2.10 and 8, and
    /// RFC 9001 section 4.6.3).
    fn terms(&self, own: &Early) -> [u8; 32] {
        let protocol = self.agreed.protocol.as_deref().unwrap_or_default();
        let carrier = self.carrier.as_ref();
        let quic = carrier.map_or(&[][..], |carrier| &carrier.terms);
        let all = [
            &[u8::from(carrier.is_some())],
            &sized(1, protocol)[..],
            &sized(2, quic),
            &own.terms,
        ];
        hash(256, &all.concat()).try_into().unwrap_or_default()
    }
    /// Whether the early data of a client counts: its session has to be the first on its list, and
    /// all as it was then, and its first message has to be a new one.
    fn takes_early(&self, site: &Site, suite: Suite, offer: &Offer) -> bool {
        let (Some(own), Some(ahead)) = (&site.early, &offer.past.ahead) else {
            return false;
        };
        let theirs = u64::from(offer.age.wrapping_sub(ahead.mask));
        let age = (time().as_millis() as u64).checked_sub(ahead.issued);
        offer.place == 0
            && offer.past.suite.id == suite.id
            && ahead.terms == self.terms(own)
            && age.is_some_and(|age| age.abs_diff(theirs) <= OFF)
            && own.once.is_new(&offer.binder)
    }
    /// Ask for the first message again, with a half for a group that the client has none for
    /// yet (section 4.1.4).
    fn retry(
        &mut self,
        suite: Suite,
        asked: &Asked,
        whole: &[u8],
        group: u16,
    ) -> Result<(), Failure> {
        let ext = [extension(43, &[3, 4]), extension(51, &group.to_be_bytes())].concat();
        let retry = reply(&RETRY, asked.session, suite, &ext);
        self.say(&retry);
        if self.carrier.is_none() {
            self.out.extend(CHANGE);
        }
        self.log = retried(suite.bits, whole, &retry, &[]);
        if asked.early {
            self.skip = EARLY;
        }
        self.phase = Phase::Hello(Some(group));
        Ok(())
    }
    /// The first session that the client offers and that may go on, with its place on the list
    /// (section 4.2.11). The log ends with the message that offers it.
    fn offered(
        &self,
        site: &Site,
        suite: Suite,
        offered: Offered,
    ) -> Result<Option<Offer>, Failure> {
        let known = self.log.len() - offered.size;
        let (mut names, mut binders) = (offered.names, offered.binders);
        // Nobody has more than a few for one server.
        for place in 0..4u16 {
            if names.is_empty() {
                break;
            }
            let name = vector(&mut names, 2)?;
            let age = number(&mut names, 4)? as u32;
            let binder = vector(&mut binders, 1)?;
            let state = match &site.sessions {
                Some(sessions) if site.tickets.is_none() => sessions.get(name),
                _ => site.unsealed(name),
            };
            let past = site.past(Version::Tls13, state);
            let Some(past) = past.filter(|past| past.suite.bits == suite.bits) else {
                continue;
            };
            let bits = suite.bits;
            let key = session::early(bits, &past.secret);
            let key = derive(bits, &key, b"res binder", &[]);
            if !ct_eq(&finish(bits, &key, &self.log[..known]), binder) {
                return Err(Failure(51, "binder does not verify"));
            }
            return Ok(Some(Offer {
                place,
                past,
                age,
                binder: hash(256, binder).try_into().unwrap_or_default(),
            }));
        }
        Ok(None)
    }
    /// The client's last message of TLS 1.3. Now it gets tickets for later connections.
    fn finished(&mut self, own: Modern, whole: Vec<u8>) -> Result<(), Failure> {
        self.is_between()?;
        let Modern {
            site,
            schedule,
            rx,
            has_modes,
            is_early,
            since,
        } = own;
        let want = self.rx.as_ref().map(|keys| keys.finished(&self.log));
        if !want.is_some_and(|want| ct_eq(&want, &whole[4..])) {
            return Err(Failure(51, "digest check failed"));
        }
        self.log.extend(whole);
        self.phase = Phase::Open;
        let suite = rx.suite;
        if let (Some(carrier), Some(tx)) = (&mut self.carrier, &self.tx) {
            if !is_early {
                carrier.events.push(pair(Level::Application, tx, &rx));
            }
            carrier.events.push(Event::Done);
        }
        self.rx = Some(Box::new(rx));
        let bits = suite.bits;
        let master = schedule.resumption(&self.log);
        self.log = Vec::new();
        // One that goes on needs another one for the next time, and a new client can open two
        // connections at once.
        let count = match self.agreed.is_resumed {
            true => site.count.min(1),
            false => site.count,
        };
        let keeps = site.tickets.is_some() || site.sessions.is_some();
        let terms = site.early.as_ref().map(|own| self.terms(own));
        let mut tickets = Vec::new();
        for nonce in 0..count {
            if !keeps || !has_modes || site.life.is_zero() {
                break;
            }
            let mask = random::<4>()?;
            let past = Past {
                version: Version::Tls13,
                suite,
                group: self.agreed.group,
                ahead: terms.map(|terms| Ahead {
                    issued: time().as_millis() as u64,
                    mask: u32::from_be_bytes(mask),
                    terms,
                }),
                extended: true,
                // What a certificate was worth does not count for longer because the client comes
                // back often.
                since: since.unwrap_or_else(now),
                site: site.id.clone(),
                caller: self.agreed.caller.clone(),
                secret: label(bits, &master, b"resumption", &[nonce], bits / 8),
            };
            let Some(state) = site.kept(&past) else {
                break;
            };
            let name = match (&site.sessions, site.sealed(&state)?) {
                (_, Some(ticket)) => ticket,
                (Some(sessions), None) if site.tickets.is_none() => {
                    let name = random::<32>()?;
                    sessions.put(&name, &state);
                    name.to_vec()
                }
                _ => break,
            };
            let mut ticket = site.seconds().to_vec();
            ticket.extend(mask);
            ticket.extend(sized(1, &[nonce]));
            ticket.extend(sized(2, &name));
            let most = match self.carrier {
                Some(_) => ANY,
                None => MOST as u32,
            };
            let early = terms.map_or(Vec::new(), |_| extension(42, &most.to_be_bytes()));
            ticket.extend(sized(2, &early));
            tickets.extend(message(4, &ticket));
        }
        if let Some(carrier) = &mut self.carrier {
            // The keys are with the packets now.
            (self.rx, self.tx) = (None, None);
            if !tickets.is_empty() {
                let event = Event::Send(Level::Application, tickets);
                carrier.events.push(event);
            }
        } else if let Some(tx) = &mut self.tx {
            for part in tickets.chunks(16384) {
                tx.put(&mut self.out, 22, part)?;
            }
        }
        Ok(())
    }

    /// Answer with TLS 1.2 (RFC 5246 section 7.3), or with an older one.
    fn older(
        &mut self,
        (mut site, version): (Rc<Site>, Version),
        asked: &Asked,
        whole: &[u8],
        sites: &dyn Sites,
    ) -> Result<(), Failure> {
        self.agreed.version = Some(version);
        let is_old = version < Version::Tls12;
        self.log.extend(whole);
        let mut own = random::<32>()?;
        if site.has(Version::Tls13) || is_old && site.has(Version::Tls12) {
            // Section 4.1.3 of RFC 8446: so a client can tell that it was made to take less.
            own[24..].copy_from_slice(b"DOWNGRD\x01");
            own[31] = u8::from(!is_old);
        }
        let randoms = [asked.random, own];
        let suites = site.suites(version, asked.suites);
        let has_ticket = site.tickets.is_some() && asked.ticket.is_some() && self.link.is_none();
        let state = match asked
            .ticket
            .filter(|ticket| has_ticket && !ticket.is_empty())
        {
            Some(ticket) => site.unsealed(ticket),
            None => {
                let sessions = site.sessions.as_ref();
                let sessions =
                    sessions.filter(|_| !asked.session.is_empty() && self.link.is_none());
                sessions.and_then(|own| own.get(asked.session))
            }
        };
        let past = site.past(version, state);
        let past = past.filter(|past| suites.contains(&past.suite));
        if let Some(past) = &past {
            // RFC 7627 section 5.3.
            if past.extended && !asked.extended {
                return Err(Failure(40, "inconsistent extms"));
            }
        }
        let past = past.filter(|past| past.extended == asked.extended);
        if past.is_none() {
            let whole = sites.with_identities(&site, &self.agreed);
            site = whole.ok_or(NO_IDENTITY)?;
        }

        // What goes with a suite that has one of both.
        let none = Codes::default();
        let groups = asked.groups.unwrap_or(none);
        // RFC 8422 section 4: without a list, the client leaves it to the server.
        let has = |group: u16| asked.groups.is_none() || groups.has(group);
        let mut common = site
            .groups
            .iter()
            .copied()
            .filter(|own| exchange::older(*own));
        let group = match asked.groups {
            Some(groups) => common.find(|own| groups.has(*own)),
            None => common.find(|own| *own == P256),
        };
        let schemes = asked.schemes.unwrap_or(none);
        // The client has to know the curve of the key too, which another key may have.
        let (curved, rsa) = match is_old {
            true => (site.old_signer(true, has), site.old_signer(false, has)),
            false => (
                site.signer(schemes, false, |scheme, own| {
                    cert::curved(scheme) && own.group.is_none_or(has)
                }),
                site.signer(schemes, false, |scheme, _| !cert::curved(scheme)),
            ),
        };
        let decrypts = |(own, _): &(Rc<Identity>, _)| cert::rsa_key(&own.chain).is_some();
        let decrypts = site.identities.iter().position(decrypts);
        // A list of schemes is about the certificate, even where nothing is signed with its key.
        let decrypts = decrypts.filter(|_| site.schemes.is_empty() || rsa.is_some());
        let choose = |suite: &Suite| {
            let signer = match suite.by {
                By::Ecdsa => curved.as_ref().filter(|_| group.is_some()),
                By::Curve => rsa.as_ref().filter(|_| group.is_some()),
                By::Field => rsa.as_ref().filter(|_| site.field.is_some()),
                By::Rsa => return decrypts.map(|place| (*suite, Signer { place, scheme: 0 })),
                _ => None,
            };
            signer.map(|own| (*suite, Signer { ..*own }))
        };
        let (suite, signer) = match &past {
            Some(past) => (
                past.suite,
                Signer {
                    place: 0,
                    scheme: 0,
                },
            ),
            None => {
                let found = suites.iter().find_map(choose);
                found.ok_or(Failure(40, "no shared cipher"))?
            }
        };
        self.agreed.suite = suite.id;
        let outside = asked.outside && suite.mac > 0;
        let mut ext = Vec::new();
        if asked.guarded {
            ext.extend(extension(0xff01, &[0]));
        }
        if asked.name.is_some() && past.is_none() {
            ext.extend(extension(0, &[]));
        }
        if asked.has_points && matches!(suite.by, By::Ecdsa | By::Curve) {
            ext.extend(extension(11, &[1, 0]));
        }
        if has_ticket {
            ext.extend(extension(35, &[]));
        }
        if outside {
            ext.extend(extension(22, &[]));
        }
        if asked.extended {
            ext.extend(extension(23, &[]));
        }
        ext.extend(self.protocol());
        let start = self.log.len();
        if let Some(past) = past {
            self.agreed.is_resumed = true;
            self.agreed.group = past.group;
            self.agreed.caller.clone_from(&past.caller);
            self.agreed.session = asked.session.to_vec();
            self.log.extend(reply(&own, asked.session, suite, &ext));
            let (rx, tx) = self.keys(&past, &randoms, outside);
            let own = Older {
                site,
                past,
                tx: None,
                has_ticket,
            };
            let hello = self.log[start..].to_vec();
            self.say(&hello);
            self.last(&own, tx)?;
            self.phase = Phase::Change(Box::new(own), Box::new(rx));
            return Ok(());
        }
        let (own_identity, staple) = &site.identities[signer.place];
        let staple = staple.as_ref().filter(|_| asked.wants_status);
        let staple = staple.and_then(|own| own.get());
        if staple.is_some() {
            ext.extend(extension(5, &[]));
        }
        // The number of the session, for a client that does not get all of it.
        let mut session = Vec::new();
        if (site.has_numbers || site.sessions.is_some()) && !has_ticket {
            session = random::<32>()?.to_vec();
        }
        self.agreed.session.clone_from(&session);
        self.log.extend(reply(&own, &session, suite, &ext));
        let chain: Vec<u8> = own_identity
            .chain
            .iter()
            .flat_map(|raw| sized(3, raw))
            .collect();
        self.log.extend(message(11, &sized(3, &chain)));
        if let Some(staple) = staple {
            self.log.extend(message(22, &status(&staple)));
        }
        let missing = Failure(40, "no shared group");
        let (half, exchange) = match suite.by {
            By::Rsa => (Half::Rsa(Rc::clone(own_identity)), Vec::new()),
            By::Field => {
                let [modulus, base] = site.field.as_ref().ok_or(missing)?;
                let own = dh::Secret::new(modulus, base)?.ok_or(missing)?;
                let exchange = [modulus, base, &own.public()]
                    .map(|own| sized(2, own))
                    .concat();
                (Half::Field(own), exchange)
            }
            _ => {
                let group = group.ok_or(missing)?;
                self.agreed.group = group;
                let own = exchange::Secrets::new(&[group])?;
                let public = sized(1, &own.public(group)?);
                let exchange = [&[3], &group.to_be_bytes()[..], &public].concat();
                (Half::Curve(own), exchange)
            }
        };
        if !exchange.is_empty() {
            let text = [&randoms[0][..], &randoms[1], &exchange].concat();
            let bad = |_| Failure(80, "no signature");
            let signature = match is_old {
                true => sized(2, &own_identity.sign_of_old(&text).map_err(bad)?),
                false => {
                    let own = own_identity.sign(signer.scheme, &text).map_err(bad)?;
                    extension(signer.scheme, &own)
                }
            };
            let body = [exchange, signature].concat();
            self.log.extend(message(12, &body));
        }
        let asks = site
            .callers
            .as_ref()
            .map(|own| own.request(version, &site.client_schemes));
        self.log.extend(asks.iter().flatten());
        self.log.extend(message(14, &[]));
        let flight = self.log[start..].to_vec();
        self.say(&flight);
        let next = Box::new(Exchange {
            site,
            suite,
            half,
            randoms,
            version: match self.link {
                Some(_) => u16::from_be_bytes(DATAGRAMS),
                None => asked.version,
            },
            extended: asked.extended,
            outside,
            has_ticket,
        });
        self.phase = match asks {
            Some(_) => Phase::OlderShown(next),
            None => Phase::Key(next),
        };
        Ok(())
    }
    /// The client's half of the secret (RFC 5246 section 7.4.7).
    fn key(&mut self, own: Exchange, whole: Vec<u8>) -> Result<(), Failure> {
        self.is_between()?;
        let bad = Failure(47, "bad key share");
        let mut body = &whole[4..];
        let shared = match &own.half {
            Half::Curve(secrets) => {
                let peer = vector(&mut body, 1)?;
                secrets.shared(self.agreed.group, peer).map_err(|_| bad)?
            }
            Half::Field(secret) => {
                let shared = secret.shared(vector(&mut body, 2)?).ok_or(bad)?;
                premaster::bare(shared)
            }
            Half::Rsa(identity) => {
                let sealed = vector(&mut body, 2)?;
                identity.unsealed(sealed, own.version, random()?).to_vec()
            }
        };
        ensure(body.is_empty())?;
        self.log.extend(&whole);
        let log = own.extended.then(|| self.past());
        let [client, server] = &own.randoms;
        let past = Past {
            version: own.suite.version,
            suite: own.suite,
            group: self.agreed.group,
            extended: own.extended,
            since: now(),
            site: own.site.id.clone(),
            caller: None,
            ahead: None,
            secret: master(own.suite.bits, &shared, log.as_deref(), client, server),
        };
        let (rx, tx) = self.keys(&past, &own.randoms, own.outside);
        let own = Older {
            site: own.site,
            past,
            tx: Some(tx),
            has_ticket: own.has_ticket,
        };
        let (own, rx) = (Box::new(own), Box::new(rx));
        self.phase = match self.chain.is_empty() {
            true => Phase::Change(own, rx),
            false => Phase::OlderProof(own, rx),
        };
        Ok(())
    }
    /// The client seals what it says from now on.
    fn change(&mut self, data: &[u8]) -> Result<(), Failure> {
        self.is_between()?;
        match std::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Change(own, rx) if data == [1] => {
                self.rx = Some(rx);
                self.phase = Phase::OlderFinished(own);
                Ok(())
            }
            _ => Err(Failure(10, "unexpected message")),
        }
    }
    /// The server's last messages of TLS 1.2: a ticket, the change of keys, and Finished.
    fn last(&mut self, own: &Older, mut tx: Traffic) -> Result<(), Failure> {
        if own.has_ticket {
            // An empty one stands for none (RFC 5077 section 3.3).
            let ticket = match own.site.kept(&own.past) {
                Some(state) => own.site.sealed(&state)?.unwrap_or_default(),
                None => Vec::new(),
            };
            let ticket = [&own.site.seconds()[..], &sized(2, &ticket)].concat();
            let ticket = message(4, &ticket);
            self.say(&ticket);
            self.log.extend(ticket);
        }
        let mut change = CHANGE;
        change[2] = self.minor();
        self.out.extend(change);
        let end = finished(tx.suite.bits, &own.past.secret, "server", &self.past());
        let end = message(20, &end);
        tx.put(&mut self.out, 22, &end)?;
        self.log.extend(end);
        self.tx = Some(Box::new(tx));
        Ok(())
    }
    fn older_finished(&mut self, mut own: Older, whole: Vec<u8>) -> Result<(), Failure> {
        self.is_between()?;
        let past = &own.past;
        let want = finished(past.suite.bits, &past.secret, "client", &self.past());
        if !ct_eq(&want, &whole[4..]) {
            return Err(Failure(51, "digest check failed"));
        }
        self.log.extend(whole);
        if let Some(tx) = own.tx.take() {
            let name = self.agreed.session.as_slice().try_into();
            if let (Some(sessions), Ok(name)) = (&own.site.sessions, name) {
                if let Some(state) = own.site.kept(&own.past) {
                    sessions.put(name, &state);
                }
            }
            self.last(&own, tx)?;
        }
        self.log = Vec::new();
        self.phase = Phase::Open;
        Ok(())
    }
}

/// The client's and the server's keys of TLS 1.2.
fn keys(past: &Past, [client, server]: &[[u8; 32]; 2], outside: bool) -> (Traffic, Traffic) {
    let randoms = [&server[..], client].concat();
    Traffic::older(past.suite, &past.secret, &randoms, outside)
}
/// Keys that nobody uses.
fn blank(suite: Suite) -> Traffic {
    Traffic::new(suite, vec![0; suite.bits / 8])
}
/// ServerHello, or the one that asks again.
fn reply(random: &[u8; 32], session: &[u8], suite: Suite, extensions: &[u8]) -> Vec<u8> {
    let mut hello = vec![3, suite.version.minor()];
    hello.extend(random);
    hello.extend(sized(1, session));
    hello.extend(suite.id.to_be_bytes());
    hello.push(0);
    if !extensions.is_empty() {
        hello.extend(sized(2, extensions));
    }
    message(2, &hello)
}
/// CertificateStatus (RFC 6066 section 8).
fn status(response: &[u8]) -> Vec<u8> {
    [&[1], &sized(3, response)[..]].concat()
}
