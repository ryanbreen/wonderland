//! The commands of a security key (section 6 of CTAP).
use super::{
    cbor::Value,
    hid::{command::CBOR, Broken, Channel, Pipe, MOST},
    pin::{digest, point, uncompressed, Shared, Ticket, Way},
};
use bu_cipher::{ec, hash, random};

/// The numbers of the commands, with the older one for the list of keys that some still have.
pub(crate) mod order {
    pub const MAKE: u8 = 1;
    pub const SIGN: u8 = 2;
    pub const INFO: u8 = 4;
    pub const PIN: u8 = 6;
    pub const KEPT: u8 = 0x0a;
    pub const KEPT_BEFORE: u8 = 0x41;
}
/// The answers of a key that are not yes (section 8.2).
pub mod status {
    pub const EXCLUDED: u8 = 0x19;
    pub const NO_ALGORITHM: u8 = 0x26;
    pub const DENIED: u8 = 0x27;
    pub const FULL: u8 = 0x28;
    pub const NO_OPTION: u8 = 0x2b;
    pub const NO_CREDENTIALS: u8 = 0x2e;
    pub const NOT_TOUCHED: u8 = 0x2f;
    pub const PIN_WRONG: u8 = 0x31;
    pub const PIN_BLOCKED: u8 = 0x32;
    pub const PIN_REFUSED: u8 = 0x33;
    pub const PIN_PAUSED: u8 = 0x34;
    pub const PIN_MISSING: u8 = 0x35;
    pub const PIN_NEEDED: u8 = 0x36;
}
/// What a ticket is good for (section 6.5.5.7).
pub mod permission {
    pub const MAKE: u8 = 1;
    pub const SIGN: u8 = 2;
    pub const LIST: u8 = 4;
}
/// ECDSA of P-256 with SHA-256, and EdDSA (RFC 9053, tables 1 and 2).
pub(crate) const ES256: i64 = -7;
pub(crate) const EDDSA: i64 = -8;
/// The bits of a byte in what a key says (WebAuthn, section 6.1).
pub(crate) const HAS_KEY: u8 = 0x40;
pub(crate) const HAS_MORE: u8 = 0x80;

/// Why a key did not do something.
#[derive(Debug)]
pub enum Failure {
    /// The way to it broke.
    Broken(Broken),
    /// It said no with this number.
    Status(u8),
    /// It cannot do this at all.
    Unable(&'static str),
    /// Its answer makes no sense.
    Wrong(&'static str),
}
impl From<Broken> for Failure {
    fn from(why: Broken) -> Self {
        Self::Broken(why)
    }
}
impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Broken(error.into())
    }
}
/// Whether somebody has unplugged the key: ENXIO, or ENODEV, and what macOS tells in its own way.
fn is_gone(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(6 | 19)) || error.kind() == std::io::ErrorKind::NotConnected
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use status::*;
        f.write_str(match self {
            Self::Broken(Broken::Io(error)) if is_gone(error) => "the security key is gone",
            Self::Broken(Broken::Io(error)) => return error.fmt(f),
            Self::Broken(Broken::Silent) => "the security key does not answer",
            Self::Broken(Broken::Refused(why)) => {
                return write!(f, "the security key refused a message (error {why})")
            }
            Self::Broken(Broken::Wrong) => "the device does not answer as a security key",
            Self::Unable(what) => return write!(f, "the security key has no {what}"),
            Self::Wrong(what) => return write!(f, "the security key sent {what}"),
            Self::Status(EXCLUDED) => "the security key has such a key already",
            Self::Status(NO_ALGORITHM) => "the security key cannot make keys of this type",
            Self::Status(DENIED | NOT_TOUCHED) => "nobody touched the security key in time",
            Self::Status(FULL) => "the security key has no room for another key",
            Self::Status(NO_CREDENTIALS) => "the security key does not have this key",
            Self::Status(PIN_WRONG) => "the PIN is wrong",
            Self::Status(PIN_BLOCKED) => "the PIN is blocked, after too many wrong ones",
            Self::Status(PIN_REFUSED) => "the security key did not take the PIN",
            Self::Status(PIN_PAUSED) => {
                "the security key takes no PIN until it is plugged in again, after three wrong ones"
            }
            Self::Status(PIN_MISSING) => "the security key has no PIN yet",
            Self::Status(PIN_NEEDED) => "the security key wants its PIN",
            Self::Status(other) => return write!(f, "the security key gave error {other:#04x}"),
        })
    }
}
type Result<T> = std::result::Result<T, Failure>;

/// What a key says about itself.
#[derive(Debug)]
pub struct Info {
    pub versions: Vec<String>,
    pub extensions: Vec<String>,
    options: Vec<(String, bool)>,
    ways: Vec<i64>,
    most: usize,
}
impl Info {
    fn read(own: &Value) -> Self {
        let texts = |at: i64| -> Vec<String> {
            let all = own.at(at).map_or(&[][..], Value::list).iter();
            all.filter_map(|own| own.text().map(str::to_string))
                .collect()
        };
        let options = match own.at(4) {
            Some(Value::Map(all)) => {
                let all = all.iter();
                all.filter_map(|(name, own)| Some((name.text()?.into(), own.flag()?)))
                    .collect()
            }
            _ => Vec::new(),
        };
        let ways = own.at(6).map_or(&[][..], Value::list).iter();
        let most = own.at(5).and_then(Value::number);
        Self {
            versions: texts(1),
            extensions: texts(2),
            options,
            ways: ways.filter_map(Value::number).collect(),
            most: most.and_then(|own| own.try_into().ok()).unwrap_or(1024),
        }
    }
    /// Whether the key can do something that not all can. None is for one that it does not name.
    pub fn option(&self, name: &str) -> Option<bool> {
        let own = self.options.iter().find(|(own, _)| own == name);
        own.map(|(_, on)| *on)
    }
    pub fn has_pin(&self) -> bool {
        self.option("clientPin") == Some(true)
    }
    /// Whether the key knows its user by something that it has itself, such as a finger.
    pub fn knows_user(&self) -> bool {
        self.option("uv") == Some(true)
    }
}

/// A public key that a security key made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Public {
    Ed25519(Vec<u8>),
    /// The uncompressed point.
    P256(Vec<u8>),
}
impl Public {
    fn read(own: &Value) -> Option<Self> {
        let number = |at: i64| own.at(at).and_then(Value::number);
        if number(1) == Some(1) {
            let key = own.at(-2)?.bytes()?;
            let fits = number(-1) == Some(6) && key.len() == 32;
            return fits.then(|| Self::Ed25519(key.to_vec()));
        }
        uncompressed(own).map(Self::P256)
    }
    #[cfg(any(test, feature = "fixture"))]
    pub(crate) fn write(&self) -> Value {
        match self {
            Self::Ed25519(own) => Value::numbered(vec![
                (1, 1.into()),
                (3, EDDSA.into()),
                (-1, 6.into()),
                (-2, own[..].into()),
            ]),
            Self::P256(own) => point(own, ES256),
        }
    }
}

/// What a new key is to be.
pub struct Wish<'a> {
    /// Whom it is for: the text that WebAuthn calls the ID of the relying party.
    pub application: &'a str,
    /// 32 bytes that the statement of the maker is about.
    pub challenge: &'a [u8],
    pub user: &'a [u8],
    pub user_name: &'a str,
    /// Ed25519, or P-256.
    pub edwards: bool,
    /// The security key keeps it, and can list it later.
    pub kept: bool,
    /// Each use needs the PIN, or a finger.
    pub verified: bool,
}
/// A new key.
#[derive(Debug)]
pub struct Made {
    pub public: Public,
    /// What the security key wants to see again to use it.
    pub handle: Vec<u8>,
    pub flags: u8,
    /// All that the maker signed but for the challenge, with the signature, and the certificate of
    /// the maker if there is one.
    pub data: Vec<u8>,
    pub signature: Vec<u8>,
    pub certificate: Vec<u8>,
}
/// A signature, which is over the hash of the application, the flags, the count, and the hash of the
/// message.
#[derive(Debug)]
pub struct Signed {
    pub flags: u8,
    pub count: u32,
    /// One of Ed25519, or one of ECDSA in DER.
    pub signature: Vec<u8>,
}
/// A key that the security key keeps.
#[derive(Debug)]
pub struct Kept {
    pub application: String,
    pub user: Vec<u8>,
    pub user_name: String,
    pub handle: Vec<u8>,
    pub public: Public,
    /// The level of section 12.1, where 3 needs the PIN for each use.
    pub protection: i64,
}

fn descriptor(handle: &[u8]) -> Value {
    Value::named(vec![("id", handle.into()), ("type", "public-key".into())])
}
fn handle(own: &Value) -> Option<Vec<u8>> {
    Some(own.get("id")?.bytes()?.to_vec())
}

/// An open security key.
pub struct Token<P> {
    channel: Channel<P>,
    pub info: Info,
    /// Runs when the key waits for its user.
    waits: Box<dyn FnMut()>,
}
impl<P: Pipe> Token<P> {
    pub fn open(pipe: P, waits: Box<dyn FnMut()>) -> Result<Self> {
        const HAS_CBOR: u8 = 4;
        let channel = Channel::open(pipe)?;
        if channel.abilities & HAS_CBOR == 0 {
            return Err(Failure::Unable("FIDO2, only the older U2F"));
        }
        let mut token = Self {
            channel,
            info: Info::read(&Value::Nothing),
            waits,
        };
        let own = token.ask(order::INFO, None)?;
        token.info = Info::read(&own);
        Ok(token)
    }
    fn ask(&mut self, order: u8, about: Option<Value>) -> Result<Value> {
        let mut message = vec![order];
        about.iter().for_each(|own| message.extend(own.write()));
        // The specification lets a key drop what is longer.
        if message.len() > self.info.most.clamp(1024, MOST) {
            return Err(Failure::Unable("room for a message of this size"));
        }
        let answer = self.channel.ask(CBOR, &message, &mut self.waits)?;
        let (status, own) = answer.split_first().ok_or(Failure::Wrong("nothing"))?;
        if *status != 0 {
            return Err(Failure::Status(*status));
        }
        if own.is_empty() {
            return Ok(Value::Nothing);
        }
        let own = Value::read(own).filter(|(_, rest)| rest.is_empty());
        own.map(|(own, _)| own)
            .ok_or(Failure::Wrong("an answer without its form"))
    }
    /// Get a ticket with the PIN, or without one where the key knows its user by itself. An older key
    /// gives one for all, whatever is asked for.
    pub fn ticket(
        &mut self,
        pin: Option<&[u8]>,
        rights: u8,
        application: Option<&str>,
    ) -> Result<Ticket> {
        const AGREE: i64 = 2;
        const BY_PIN_BEFORE: i64 = 5;
        const BY_USER: i64 = 6;
        const BY_PIN: i64 = 9;
        let way = self.info.ways.iter().find_map(|way| match way {
            1 => Some(Way::One),
            2 => Some(Way::Two),
            _ => None,
        });
        let way = way.ok_or(Failure::Unable("way to take a PIN that is known here"))?;
        let number = |way: Way| Value::Number(way as i64);
        let answer = self.ask(
            order::PIN,
            Some(Value::numbered(vec![(1, number(way)), (2, AGREE.into())])),
        )?;
        let wrong = Failure::Wrong("no point to agree on a secret");
        let peer = answer.at(1).and_then(uncompressed).ok_or(wrong)?;
        let mut seed = random()?;
        let own = ec::Name::P256.secret(&seed);
        bu_sys::wipe(&mut seed);
        let shared = Shared::new(way, &*own, &peer).ok_or(Failure::Wrong("a point of no curve"))?;
        // The number is not the one of the algorithm that is used, says section 6.5.6.
        let mut about = vec![(1, number(way)), (3, point(&own.public(), -25))];
        if let Some(pin) = pin {
            let mut digest = digest(pin);
            about.push((6, shared.seal(&digest)?.as_slice().into()));
            bu_sys::wipe(&mut digest);
        }
        let new = self.info.option("pinUvAuthToken") == Some(true);
        about.push((
            2,
            match (pin, new) {
                (Some(_), false) => BY_PIN_BEFORE.into(),
                (Some(_), true) => BY_PIN.into(),
                (None, true) => BY_USER.into(),
                (None, false) => {
                    return Err(Failure::Unable("ticket for its own way to know the user"))
                }
            },
        ));
        if new {
            about.push((9, i64::from(rights).into()));
            about.extend(application.map(|own| (10, own.into())));
        }
        let answer = self.ask(order::PIN, Some(Value::numbered(about)))?;
        let sealed = answer.at(2).and_then(Value::bytes);
        let secret = sealed.and_then(|own| shared.open(own));
        let secret = secret.filter(|own| matches!(own.len(), 16 | 32));
        let secret = secret.ok_or(Failure::Wrong("no ticket"))?;
        Ok(Ticket { way, secret })
    }
    fn stamped(about: &mut Vec<(i64, Value)>, at: i64, ticket: Option<&Ticket>, text: &[u8]) {
        if let Some(ticket) = ticket {
            about.push((at, ticket.stamp(text)));
            about.push((at + 1, (ticket.way as i64).into()));
        }
    }
    /// Make a key. The user touches the security key for that.
    pub fn make(&mut self, wish: &Wish, ticket: Option<&Ticket>) -> Result<Made> {
        let algorithm = if wish.edwards { EDDSA } else { ES256 };
        let kind = Value::named(vec![
            ("alg", algorithm.into()),
            ("type", "public-key".into()),
        ]);
        let name: Value = wish.user_name.into();
        let user = vec![
            ("id", wish.user.into()),
            ("name", name.clone()),
            ("displayName", name),
        ];
        let mut about = vec![
            (1, wish.challenge.into()),
            (2, Value::named(vec![("id", wish.application.into())])),
            (3, Value::named(user)),
            (4, Value::List(vec![kind])),
        ];
        if wish.verified {
            if !self.info.extensions.iter().any(|own| own == "credProtect") {
                return Err(Failure::Unable("way to want its PIN for each use of a key"));
            }
            about.push((6, Value::named(vec![("credProtect", 3.into())])));
        } else if wish.kept && self.info.extensions.iter().any(|own| own == "credProtect") {
            // Whoever finds the key learns nothing from it without the PIN.
            about.push((6, Value::named(vec![("credProtect", 2.into())])));
        }
        if wish.kept {
            about.push((7, Value::named(vec![("rk", true.into())])));
        }
        Self::stamped(&mut about, 8, ticket, wish.challenge);
        let answer = self.ask(order::MAKE, Some(Value::numbered(about)))?;
        let made = || {
            let data = answer.at(2)?.bytes()?;
            let (flags, _, rest) = head(data, wish.application)?;
            // The number of the model, and the handle after its size.
            let rest = rest.get(16..).filter(|_| flags & HAS_KEY != 0)?;
            let (size, rest) = rest.split_first_chunk::<2>()?;
            let (handle, rest) = rest.split_at_checked(u16::from_be_bytes(*size).into())?;
            let statement = answer.at(3);
            let part = |name: &str| statement.and_then(|own| own.get(name));
            let certificate = part("x5c").and_then(|own| own.list().first());
            let bytes =
                |own: Option<&Value>| own.and_then(Value::bytes).unwrap_or_default().to_vec();
            Some(Made {
                public: Public::read(&Value::read(rest)?.0)?,
                handle: handle.to_vec(),
                flags,
                data: data.to_vec(),
                signature: bytes(part("sig")),
                certificate: bytes(certificate),
            })
        };
        let made = made().ok_or(Failure::Wrong("no new key"))?;
        if matches!(made.public, Public::Ed25519(_)) != wish.edwards || made.handle.is_empty() {
            return Err(Failure::Wrong("a key of another type"));
        }
        Ok(made)
    }
    /// Sign the hash of a message with the key of this handle. `touch` is no for a question whether the
    /// security key has it, which needs no user.
    pub fn sign(
        &mut self,
        application: &str,
        digest: &[u8],
        own: &[u8],
        touch: bool,
        ticket: Option<&Ticket>,
    ) -> Result<Signed> {
        let mut about = vec![
            (1, application.into()),
            (2, digest.into()),
            (3, Value::List(vec![descriptor(own)])),
        ];
        if !touch {
            about.push((5, Value::named(vec![("up", false.into())])));
        }
        Self::stamped(&mut about, 6, ticket, digest);
        let answer = self.ask(order::SIGN, Some(Value::numbered(about)))?;
        let signed = || {
            let (flags, count, rest) = head(answer.at(2)?.bytes()?, application)?;
            // What stands behind would be signed too, and nobody could check that.
            let whole = rest.is_empty() && flags & (HAS_KEY | HAS_MORE) == 0;
            let signature = answer.at(3)?.bytes()?.to_vec();
            whole.then_some(Signed {
                flags,
                count,
                signature,
            })
        };
        signed().ok_or(Failure::Wrong("no signature"))
    }
    /// The number of the command for lists.
    fn lister(&self) -> Result<u8> {
        match () {
            () if self.info.option("credMgmt") == Some(true) => Ok(order::KEPT),
            () if self.info.option("credentialMgmtPreview") == Some(true) => Ok(order::KEPT_BEFORE),
            () => Err(Failure::Unable("list of its keys")),
        }
    }
    /// All keys that it keeps for applications that `wanted` takes.
    pub fn kept(&mut self, ticket: &Ticket, wanted: impl Fn(&str) -> bool) -> Result<Vec<Kept>> {
        // First whom they are for, and then the keys for each of these.
        let order = self.lister()?;
        let mut answer = match self.ask(order, Some(listed(ticket, 2, None))) {
            Err(Failure::Status(status::NO_CREDENTIALS)) => return Ok(Vec::new()),
            answer => answer?,
        };
        let mut all = Vec::new();
        let mut left = count(&answer, 5);
        while left > 0 {
            let name = answer
                .at(3)
                .and_then(|own| own.get("id"))
                .and_then(Value::text);
            let digest = answer.at(4).and_then(Value::bytes);
            all.extend(
                name.zip(digest)
                    .map(|(name, own)| (name.to_string(), own.to_vec())),
            );
            left -= 1;
            if left > 0 {
                answer = self.ask(order, Some(further(3)))?;
            }
        }
        let mut found = Vec::new();
        for (application, digest) in all {
            // The name can be cut short. Its hash is whole.
            if wanted(&application) && hash(256, application.as_bytes()) == digest {
                found.extend(self.kept_for(ticket, &application)?);
            }
        }
        Ok(found)
    }
    /// The keys that it keeps for one application.
    pub fn kept_for(&mut self, ticket: &Ticket, application: &str) -> Result<Vec<Kept>> {
        let order = self.lister()?;
        let digest = hash(256, application.as_bytes());
        let about = Value::numbered(vec![(1, digest[..].into())]);
        let mut answer = match self.ask(order, Some(listed(ticket, 4, Some(about)))) {
            Err(Failure::Status(status::NO_CREDENTIALS)) => return Ok(Vec::new()),
            answer => answer?,
        };
        let mut found = Vec::new();
        let mut left = count(&answer, 9);
        while left > 0 {
            let own = || {
                let user = answer.at(6);
                let part = |name: &str| user.and_then(|own| own.get(name));
                Some(Kept {
                    application: application.into(),
                    user: part("id")
                        .and_then(Value::bytes)
                        .unwrap_or_default()
                        .to_vec(),
                    user_name: part("name")
                        .and_then(Value::text)
                        .unwrap_or_default()
                        .into(),
                    handle: handle(answer.at(7)?)?,
                    public: Public::read(answer.at(8)?)?,
                    protection: answer.at(10).and_then(Value::number).unwrap_or(1),
                })
            };
            found.extend(own());
            left -= 1;
            if left > 0 {
                answer = self.ask(order, Some(further(5)))?;
            }
        }
        Ok(found)
    }
}
/// The start of a list, which needs the ticket.
fn listed(ticket: &Ticket, number: u8, more: Option<Value>) -> Value {
    let text = more.as_ref().map(Value::write).unwrap_or_default();
    let mut about = vec![(1, i64::from(number).into())];
    about.extend(more.map(|own| (2, own)));
    let text = [&[number][..], &text].concat();
    about.push((3, (ticket.way as i64).into()));
    about.push((4, ticket.stamp(&text)));
    Value::numbered(about)
}
/// The question for what comes next in it.
fn further(number: i64) -> Value {
    Value::numbered(vec![(1, number.into())])
}
/// How much a list has. No security key has room for so many.
fn count(own: &Value, at: i64) -> i64 {
    const MANY: i64 = 10_000;
    own.at(at).and_then(Value::number).unwrap_or(1).min(MANY)
}
/// The flags and the count at the start of what a key says about this application, and the rest.
fn head<'a>(data: &'a [u8], application: &str) -> Option<(u8, u32, &'a [u8])> {
    let (name, rest) = data.split_at_checked(32)?;
    let (flags, rest) = rest.split_first()?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let fits = name == hash(256, application.as_bytes());
    fits.then_some((*flags, u32::from_be_bytes(*count), rest))
}
