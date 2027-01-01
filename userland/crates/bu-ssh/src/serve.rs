//! The side of a server: the other half of each key exchange, and the messages above the
//! transport, which come and go without waiting once a user is logged in.
use super::{
    bound::OFFER,
    certificate,
    channel::GLOBAL,
    groups::Groups,
    hard,
    host::{self, Kind, Proof},
    kex,
    transport::{
        number::{GROUP, GROUP_INIT, GROUP_REQUEST, KEX_INIT},
        Agreed, Made, Offer, Own, Transport, PINGS, SIGNATURES,
    },
    wire::{Fields, Put},
    Agent, Error, Key, Link, Result, Stream,
};
use bu_cipher::dh;
use bu_krb5::Host;
use std::{
    net::IpAddr,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

const ODD: Error = Error::Wrong("something that a client does not send");
/// The name of the server. OpenSSH's client uses some of what this server has only when the name
/// begins like that of its own: it then says when nobody reads the output of a program, which
/// would otherwise never end in `ssh host yes | head -1`.
const VERSION: &[u8] = b"SSH-2.0-OpenSSH_compatible_Wonderland";

/// What a server says about its keys once the user is logged in, and how a client asks it to prove
/// that it has one of them. A capture of OpenSSH 10.0 shows both: each has the keys as strings, and
/// the proof has a signature for each, of this name, the session, and the key.
const KEYS: &[u8] = b"hostkeys-00@openssh.com";
pub const PROVE: &[u8] = b"hostkeys-prove-00@openssh.com";

/// A key of the server.
#[derive(Clone)]
pub enum Signer {
    Own(Arc<Key>),
    /// The agent at a socket has the key, of which this is the public half.
    Agent(Arc<PathBuf>, Kind, Vec<u8>),
}
impl Signer {
    /// The key of this public half that the agent at the socket has. None for one whose kind is
    /// unknown here.
    pub fn agent(socket: Arc<PathBuf>, public: Vec<u8>) -> Option<Self> {
        let kind = Kind::named(Fields(&public).string().ok()?)?;
        Some(Self::Agent(socket, kind, public))
    }
    pub fn public(&self) -> &[u8] {
        match self {
            Self::Own(key) => key.public(),
            Self::Agent(.., public) => public,
        }
    }
    fn kind(&self) -> Kind {
        match self {
            Self::Own(key) => key.kind(),
            Self::Agent(_, kind, _) => *kind,
        }
    }
    fn sign(&self, algorithm: &str, message: &[u8]) -> Result<Vec<u8>> {
        /// An agent that says nothing has to be over before the time for the login is.
        const PATIENCE: Duration = Duration::from_secs(30);
        match self {
            // Nobody is there who could name a PIN, but somebody can be there to touch it.
            Self::Own(key) if key.hard().is_some() => {
                let made = hard::sign(key, &hard::Place::Any, message, &mut hard::Nobody);
                made.map_err(|why| std::io::Error::other(why.to_string()).into())
            }
            Self::Own(key) => key.sign(algorithm, message),
            Self::Agent(socket, _, public) => {
                let line = UnixStream::connect(&**socket)?;
                line.set_read_timeout(Some(PATIENCE))?;
                let made = Agent(line).sign(public, algorithm, message)?;
                made.ok_or_else(|| std::io::Error::other("the agent signs nothing").into())
            }
        }
    }
}

/// What a server has, and what a client may choose from it.
pub struct Terms {
    /// The keys, each with what the client sees of it, which is the public half or a certificate,
    /// and with the names of the signatures that the client may ask for.
    pub keys: Vec<(Signer, Vec<u8>, Vec<&'static str>)>,
    /// All keys of the server, also those with which it begins no connection.
    pub all: Vec<Signer>,
    pub exchanges: Vec<&'static str>,
    /// Those that need a ticket, and who judges it for a client at this address.
    pub ticketed: Vec<&'static str>,
    pub judge: Option<(Arc<Host>, Option<IpAddr>)>,
    pub ciphers: Vec<&'static str>,
    pub macs: Vec<&'static str>,
    /// Whether a client may ask for compression, which begins after the login.
    pub packed: bool,
    /// The bytes after which new keys are due, if not after a gigabyte.
    pub limit: Option<u64>,
    /// The signatures of users that the server takes, as a list.
    pub signatures: String,
    /// The groups for an exchange in which the server chooses one. Without them, or one that fits,
    /// it takes one of RFC 7919.
    pub groups: Option<Arc<Mutex<Groups>>>,
    /// What follows the name of the server when it greets a client.
    pub addendum: Vec<u8>,
}

/// A connection with a client.
pub type Server<S> = Link<S>;
impl<S: Stream> Link<S> {
    /// Agree on keys with the client that has connected.
    pub fn open(stream: S, terms: Terms) -> Result<Self> {
        let usual = Offer::default();
        let offer = Offer {
            packed: terms.packed,
            packings: &["none", "zlib@openssh.com"],
            exchanges: terms.exchanges,
            ticketed: terms.ticketed,
            judge: terms.judge,
            ciphers: terms.ciphers,
            macs: terms.macs,
            limit: terms.limit.unwrap_or(usual.limit),
            ..usual
        };
        let mut line = Transport::new(stream, offer);
        line.serves = true;
        let addendum = Some(&terms.addendum[..]).filter(|text| !text.is_empty());
        let name = [Some(VERSION), addendum]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        line.versions = [Vec::new(), name.join(&b' ')];
        let own = |(key, shown, names)| Own { key, shown, names };
        line.own = terms.keys.into_iter().map(own).collect();
        line.all = terms.all;
        line.groups = terms.groups;
        line.greet()?;
        line.exchange(None)?;
        if line.informed {
            line.inform(&[
                (SIGNATURES, terms.signatures.as_bytes()),
                (OFFER, b"0"),
                (PINGS, b"0"),
            ])?;
        }
        Ok(Self(line))
    }
    /// Say which signatures the server takes from the user who logs in, if the client wants to
    /// know.
    pub fn takes(&mut self, signatures: &[u8]) -> Result<()> {
        match self.0.retold {
            true => self.0.inform(&[(SIGNATURES, signatures)]),
            false => Ok(()),
        }
    }
    /// The user is logged in, and the message that says so is on its way.
    pub fn enter(&mut self) {
        self.0.enter();
    }
    /// Tell the client all keys of this server, so that it knows a new one before an old one goes.
    pub fn tell_keys(&mut self) -> Result<()> {
        let mut message = vec![GLOBAL];
        message.string(KEYS);
        message.push(0);
        self.0
            .all
            .iter()
            .for_each(|key| message.string(key.public()));
        match self.0.all.is_empty() {
            true => Ok(()),
            false => self.0.say(&message),
        }
    }
    /// The answer to a client that wants a proof for each of these keys. None if one of them is no
    /// key of this server, or cannot sign now.
    pub fn prove(&self, mut keys: Fields) -> Result<Option<Vec<u8>>> {
        let agreed = self
            .0
            .agreed
            .as_ref()
            .map(|agreed| certificate::plain(agreed.host.as_bytes()));
        let (mut answer, mut left) = (Vec::new(), self.0.all.iter().collect::<Vec<_>>());
        while !keys.0.is_empty() {
            let key = keys.string()?;
            let Some(at) = left.iter().position(|own| own.public() == key) else {
                return Ok(None);
            };
            // Each key signs once, so that a long list is no work.
            let own = left.swap_remove(at);
            let names = algorithms(own);
            let same = names.iter().find(|name| Some(name.as_bytes()) == agreed);
            let mut told = Vec::new();
            told.string(PROVE);
            told.string(self.session());
            told.string(key);
            let Some(name) = same.or(names.first()) else {
                return Ok(None);
            };
            let Ok(made) = own.sign(name, &told) else {
                return Ok(None);
            };
            answer.string(&made);
        }
        Ok(Some(answer).filter(|answer| !answer.is_empty()))
    }
}

/// The names of the signatures that a key can make, the best one first.
pub fn algorithms(key: &Signer) -> &'static [&'static str] {
    key.kind().signatures()
}
/// Those of the signatures that go with a certificate of the key.
pub fn certified(key: &Signer) -> &'static [&'static str] {
    certificate::algorithms(key.kind())
}
/// Whether a user made this signature with the key, by this algorithm. One of a security key comes
/// with what it says about the user, which can be nothing.
pub fn signed(
    key: &[u8],
    algorithm: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<Option<Proof>> {
    host::check(key, algorithm, message, signature)
}
/// Whether signatures of this name are known here, with a certificate or without one.
pub fn known(algorithm: &[u8]) -> bool {
    let algorithm = certificate::plain(algorithm);
    let mut all = Kind::ALL.iter().flat_map(|kind| kind.signatures());
    all.any(|name| name.as_bytes() == algorithm)
}

/// The half of an exchange that is the server's (RFC 4253 section 8).
pub(crate) fn answer<S: Stream>(
    line: &mut Transport<S>,
    agreed: &Agreed,
    begun: [&[u8]; 2],
) -> Result<Made> {
    let mut message = line.next(agreed.bare)?;
    let (mut secret, mut group, mut first) = (None, Vec::new(), KEX_INIT);
    if kex::theirs(agreed.exchange) {
        let (own, said) = grouped(line, &message, [GROUP_REQUEST, GROUP])?;
        (secret, group, first) = (Some(own), said, GROUP_INIT);
        message = line.next(agreed.bare)?;
    }
    if message[0] != first {
        return Err(ODD);
    }
    let half = Fields(&message[1..]).string()?;
    let (ours, shared) = match secret {
        Some(own) => (own.public(), own.shared(half)?),
        None => kex::answer(agreed.exchange, half)?,
    };
    let own = line.own.iter().find(|own| own.names.contains(&agreed.host));
    let own = own.ok_or(ODD)?.clone();
    if line.session.is_empty() {
        line.host = own.shown.clone();
    }
    let halves = [half, &ours[..]];
    let hash = line.told(agreed, begun, &own.shown, &group, halves, &shared);
    let mut reply = vec![first + 1];
    reply.string(&own.shown);
    reply.string(&ours);
    // The signature has the plain name, also when the key came with a certificate.
    let algorithm = certificate::plain(agreed.host.as_bytes());
    let algorithm = std::str::from_utf8(algorithm).map_err(|_| ODD)?;
    reply.string(&own.key.sign(algorithm, &hash)?);
    line.say(&reply)?;
    Ok(Made { shared, hash })
}
/// Choose the group that a client asks for. The second result is what both sides said about it.
pub(crate) fn grouped<S: Stream>(
    line: &mut Transport<S>,
    message: &[u8],
    [asks, answers]: [u8; 2],
) -> Result<(kex::Secret, Vec<u8>)> {
    if message[0] != asks {
        return Err(ODD);
    }
    let mut fields = Fields(&message[1..]);
    let sizes = [fields.number()?, fields.number()?, fields.number()?];
    let listed = line.groups.as_deref().map(|groups| {
        let mut groups = groups.lock().unwrap_or_else(|e| e.into_inner());
        let found = groups.take(sizes);
        found.map_or(Ok(None), |[modulus, base]| dh::Secret::new(modulus, base))
    });
    let own = match listed.transpose()?.flatten() {
        Some(own) => own,
        None => dh::Secret::named(size(sizes)?)?,
    };
    let mut reply = vec![answers];
    own.field().into_iter().for_each(|own| reply.integer(own));
    line.say(&reply)?;
    let said = [&message[1..], &reply[1..]].concat();
    Ok((kex::Secret::Group(own), said))
}
/// The bits of the group for a client that names the least, the best, and the largest size
/// (RFC 4419 section 3): one of RFC 7919.
fn size([least, best, most]: [u32; 3]) -> Result<usize> {
    let fits = |size: &u32| (least..=most).contains(size);
    let all = [2048, 3072, 4096, 8192];
    let found = all.into_iter().filter(fits).find(|size| *size >= best);
    let found = found.or_else(|| all.into_iter().rfind(fits));
    found
        .map(|size| size as usize)
        .ok_or(Error::Apart("sizes of a group", String::new()))
}

#[test]
fn a_group_has_the_size_that_the_client_asks_for() {
    assert_eq!(size([2048, 3072, 8192]).unwrap(), 3072);
    assert_eq!(size([1024, 1024, 8192]).unwrap(), 2048);
    assert_eq!(size([2048, 8192, 4096]).unwrap(), 4096);
    assert!(size([1024, 1024, 1024]).is_err());
}
