//! The side of a server: the other half of each key exchange, and the messages above the
//! transport, which come and go without waiting once a user is logged in.
use super::{
    certificate, cipher,
    host::{self, Kind},
    kex,
    transport::{
        number::{GROUP, GROUP_INIT, GROUP_REQUEST, KEX_INIT, UNIMPLEMENTED},
        Agreed, Made, Offer, Own, Transport, SIGNATURES,
    },
    wire::{Fields, Put},
    Error, Key, Result,
};
use bu_cipher::dh;
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

pub use super::{
    cipher::{CIPHERS, MACS},
    kex::EXCHANGES,
};

/// The numbers of the messages above the transport.
pub mod number {
    pub use crate::{
        channel::{
            ASK, CLOSE, DATA, EOF, GLOBAL, GLOBAL_NO, GLOBAL_YES, MORE_DATA, NO, OPEN, OPENED,
            OPEN_NO, WINDOW, YES,
        },
        transport::number::{DISCONNECT, SERVICE_ACCEPT, SERVICE_REQUEST},
    };
}

const ODD: Error = Error::Wrong("something that a client does not send");
/// The name of the server. OpenSSH's client uses some of what this server has only when the name
/// begins like that of its own: it then says when nobody reads the output of a program, which
/// would otherwise never end in `ssh host yes | head -1`.
const VERSION: &[u8] = b"SSH-2.0-OpenSSH_compatible_Wonderland";
/// What can wait of the client's messages while new keys are made. The windows of all channels
/// allow this much.
const HELD: usize = 64 << 20;

/// A connection that can also be read and written without waiting. `Read` and `Write` wait.
pub trait Stream: Read + Write {
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize>;
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize>;
}

/// What a server has, and what a client may choose from it.
pub struct Terms {
    /// The keys, each with what the client sees of it, which is the public half or a certificate,
    /// and with the names of the signatures that the client may ask for.
    pub keys: Vec<(Arc<Key>, Vec<u8>, Vec<&'static str>)>,
    pub exchanges: Vec<&'static str>,
    pub ciphers: Vec<&'static str>,
    pub macs: Vec<&'static str>,
    /// Whether a client may ask for compression, which begins after the login.
    pub packed: bool,
    /// The bytes after which new keys are due, if not after a gigabyte.
    pub limit: Option<u64>,
    /// The signatures of users that the server takes, as a list.
    pub signatures: String,
}

/// A connection with a client.
pub struct Server<S>(Transport<S>);
impl<S: Stream> Server<S> {
    /// Agree on keys with the client that has connected.
    pub fn open(stream: S, terms: Terms) -> Result<Self> {
        let usual = Offer::default();
        let offer = Offer {
            packed: terms.packed,
            packings: &["none", "zlib@openssh.com"],
            exchanges: terms.exchanges,
            ciphers: terms.ciphers,
            macs: terms.macs,
            limit: terms.limit.unwrap_or(usual.limit),
            ..usual
        };
        let mut line = Transport::new(stream, offer);
        line.serves = true;
        line.most = HELD;
        line.versions = [Vec::new(), VERSION.to_vec()];
        let own = |(key, shown, names)| Own { key, shown, names };
        line.own = terms.keys.into_iter().map(own).collect();
        line.greet()?;
        line.exchange(None)?;
        if line.informed {
            line.inform(SIGNATURES, terms.signatures.as_bytes())?;
        }
        Ok(Self(line))
    }
    pub fn stream(&self) -> &S {
        &self.0.stream
    }
    /// Say which signatures the server takes from the user who logs in, if the client wants to
    /// know.
    pub fn takes(&mut self, signatures: &[u8]) -> Result<()> {
        match self.0.retold {
            true => self.0.inform(SIGNATURES, signatures),
            false => Ok(()),
        }
    }
    /// The hash that names this session, which a login signs.
    pub fn session(&self) -> &[u8] {
        &self.0.session
    }

    /// Wait for the next message, after what is to go out is out.
    pub fn recv(&mut self) -> Result<Vec<u8>> {
        self.0.recv()
    }
    /// Read once what there is. The answer is whether there was something.
    pub fn fill(&mut self) -> Result<bool> {
        match self.0.fill(S::read_now) {
            Err(Error::Io(e)) if later(&e) => Ok(false),
            done => done.map(|()| true),
        }
    }
    /// The next message of those that have come. Only an exchange of keys waits.
    pub fn come(&mut self) -> Result<Option<Vec<u8>>> {
        self.0.come()
    }
    /// Put a message behind those that are to go out.
    pub fn say(&mut self, message: &[u8]) -> Result<()> {
        self.0.say(message)
    }
    /// Tell the client that its last message means nothing here.
    pub fn unknown(&mut self) -> Result<()> {
        let mut message = vec![UNIMPLEMENTED];
        message.number(self.0.last());
        self.0.say(&message)
    }
    /// The bytes that are to go out.
    pub fn waiting(&self) -> usize {
        self.0.out.len() - self.0.gone
    }
    /// Write as much of them as the connection takes now.
    pub fn push(&mut self) -> Result<()> {
        while self.waiting() > 0 {
            match self.0.stream.write_now(&self.0.out[self.0.gone..]) {
                Ok(0) => return Err(Error::Cut),
                Ok(n) => self.0.gone += n,
                Err(e) if later(&e) => break,
                Err(e) => return Err(e.into()),
            }
        }
        // What is out makes room when that is not much work.
        if self.0.gone >= self.waiting() {
            self.0.out.drain(..self.0.gone);
            self.0.gone = 0;
        }
        Ok(())
    }
    /// Write all of them.
    pub fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
    /// The user is logged in, and the message that says so is on its way.
    pub fn enter(&mut self) {
        self.0.enter();
    }
    /// New keys are due after so many bytes.
    pub fn limit(&mut self, bytes: u64) {
        self.0.offer.limit = bytes;
    }
    /// Whether new keys are due.
    pub fn due(&self) -> bool {
        self.0.due()
    }
    /// Agree on new keys now.
    pub fn renew(&mut self) -> Result<()> {
        self.0.exchange(None)
    }
}
fn later(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// The ciphers of this processor's order.
pub fn ciphers() -> Vec<&'static str> {
    cipher::ciphers()
}
/// The names of the signatures that a key can make, the best one first.
pub fn algorithms(key: &Key) -> &'static str {
    key.kind().algorithms()
}
/// Those of the signatures that go with a certificate of the key.
pub fn certified(key: &Key) -> &'static [&'static str] {
    certificate::algorithms(key.kind())
}
/// Whether a user made this signature with the key, by this algorithm.
pub fn signed(key: &[u8], algorithm: &[u8], message: &[u8], signature: &[u8]) -> bool {
    host::check(key, algorithm, message, signature).is_ok()
}
/// Whether signatures of this name are known here, with a certificate or without one.
pub fn known(algorithm: &[u8]) -> bool {
    let algorithm = certificate::plain(algorithm);
    let mut all = Kind::ALL
        .iter()
        .flat_map(|kind| kind.algorithms().split(','));
    all.any(|name| name.as_bytes() == algorithm)
}

/// The half of an exchange that is the server's (RFC 4253 section 8).
pub(crate) fn answer<S: Read + Write>(
    line: &mut Transport<S>,
    agreed: &Agreed,
    begun: [&[u8]; 2],
) -> Result<Made> {
    let mut message = line.next(agreed.bare)?;
    let (mut secret, mut group, mut first) = (None, Vec::new(), KEX_INIT);
    if agreed.exchange == kex::THEIRS {
        if message[0] != GROUP_REQUEST {
            return Err(ODD);
        }
        let mut fields = Fields(&message[1..]);
        let sizes = [fields.number()?, fields.number()?, fields.number()?];
        let own = dh::Secret::named(size(sizes)?)?;
        let mut reply = vec![GROUP];
        own.field().into_iter().for_each(|own| reply.integer(own));
        line.say(&reply)?;
        group = [&message[1..], &reply[1..]].concat();
        (secret, first) = (Some(kex::Secret::Group(own)), GROUP_INIT);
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
    let halves = [half, &ours[..]];
    let hash = line.told(agreed, begun, &own.shown, &group, halves, &shared);
    let mut reply = vec![first + 1];
    reply.string(&own.shown);
    reply.string(&ours);
    // The signature has the plain name, also when the key came with a certificate.
    let algorithm = agreed.host.strip_suffix(certificate::MARK);
    let algorithm = algorithm.unwrap_or(agreed.host);
    reply.string(&own.key.sign(algorithm, &hash)?);
    line.say(&reply)?;
    Ok(Made { shared, hash })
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
        .ok_or(Error::Apart("sizes of a group"))
}

#[test]
fn a_group_has_the_size_that_the_client_asks_for() {
    assert_eq!(size([2048, 3072, 8192]).unwrap(), 3072);
    assert_eq!(size([1024, 1024, 8192]).unwrap(), 2048);
    assert_eq!(size([2048, 8192, 4096]).unwrap(), 4096);
    assert!(size([1024, 1024, 1024]).is_err());
}
