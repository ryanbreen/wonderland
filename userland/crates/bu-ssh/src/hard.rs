//! Keys that a security key has. A file or an agent knows only what the security key needs to find
//! its own half again, and that one makes the signatures (`bu_fido`).
use super::{
    ask::{ask, ask_apart, ask_or_read, Notice, Secret},
    host::Kind,
    key::{fingerprint, title},
    wire::{Fields, Put},
    Key, Result,
};
use bu_cipher::{hash, random, signature::ecdsa_signature};
use bu_fido::{
    cbor::Value,
    device::{self, Device},
    permission, status, Failure, Public, Ticket, Token,
};
use std::{
    fmt,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

/// The bits of what a key wants for each signature, and of what a signature says about itself.
pub const TOUCH: u8 = 1;
pub const VERIFY: u8 = 4;
/// The security key keeps the key, and can list it.
pub const KEPT: u8 = 0x20;
/// How the names of all applications of SSH begin.
pub const APPLICATION: &str = "ssh:";
/// The provider that is no library: the program itself speaks to the security keys.
const INTERNAL: &[u8] = b"internal";
/// The environment names the provider with this, and this one is for all programs.
const VARIABLE: &str = "SSH_SK_PROVIDER";
/// How often the user can name the PIN. A security key takes no more in a row.
pub const TRIES: usize = 3;

/// What a file has beside the public key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hard {
    pub flags: u8,
    pub handle: Vec<u8>,
    /// Nothing is known to stand here, and what does stays.
    reserved: Vec<u8>,
}
impl Hard {
    pub(crate) fn read(fields: &mut Fields) -> Result<Self> {
        Ok(Self {
            flags: fields.byte()?,
            handle: fields.string()?.to_vec(),
            reserved: fields.string()?.to_vec(),
        })
    }
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.push(self.flags);
        out.string(&self.handle);
        out.string(&self.reserved);
    }
}
/// The application that a public key is for, or None for a key of another kind.
pub fn application(public: &[u8]) -> Option<&[u8]> {
    let mut fields = Fields(public);
    let parts = match Kind::named(fields.string().ok()?)? {
        Kind::SkEd25519 => 1,
        Kind::SkP256 => 2,
        _ => return None,
    };
    for _ in 0..parts {
        fields.string().ok()?;
    }
    fields.string().ok()
}

/// Where the security key is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// One that is plugged in.
    Any,
    At(PathBuf),
}
impl Place {
    /// The one of the environment.
    pub fn usual() -> std::result::Result<Self, Problem> {
        let own = std::env::var_os(VARIABLE).filter(|own| !own.is_empty());
        own.map_or(Ok(Self::Any), |own| Self::named(own.as_encoded_bytes()))
    }
    /// The place that a provider names. It can be the file of a device, its number on macOS, or the
    /// socket of a program that acts as one. The original takes a library, which would run in this program.
    pub fn named(provider: &[u8]) -> std::result::Result<Self, Problem> {
        if provider == INTERNAL {
            return Ok(Self::Any);
        }
        let path = Path::new(bu_sys::os_str(provider));
        if let Some(number) = device::number(path) {
            return Ok(Self::At(format!("{number:#x}").into()));
        }
        match std::fs::metadata(path) {
            Err(error) => Err(Problem::Closed(path.into(), error)),
            Ok(there) if there.is_file() || there.is_dir() => Err(Problem::Library(path.into())),
            Ok(_) => Ok(Self::At(path.into())),
        }
    }
    /// The one name that a device has, whatever links lead to it. A number is one already.
    pub fn sole_name(path: &Path) -> io::Result<PathBuf> {
        match device::number(path) {
            Some(_) => Ok(path.into()),
            None => path.canonicalize(),
        }
    }
}

/// Why there is no signature, or no key.
#[derive(Debug)]
pub enum Problem {
    /// None is plugged in.
    Missing,
    /// This system does not tell which ones there are.
    Nowhere(io::Error),
    /// There are several, and it is not clear which one is meant.
    Many,
    Closed(PathBuf, io::Error),
    Library(PathBuf),
    /// The user gave no right PIN.
    Pin,
    /// The security key does not have this key.
    Unknown,
    /// The name of an application or of a user has no form that a security key takes.
    Name,
    /// The security key keeps such a key already, and the user wants to keep that.
    There,
    Failed(Failure),
}
impl From<Failure> for Problem {
    fn from(why: Failure) -> Self {
        match why {
            Failure::Status(status::NO_CREDENTIALS) => Self::Unknown,
            Failure::Status(status::PIN_WRONG) => Self::Pin,
            why => Self::Failed(why),
        }
    }
}
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "device not found",
            Self::Nowhere(error) => {
                let why = bu_diag::file_error(error);
                return write!(f, "device not found: {why}");
            }
            Self::Many => "there are several security keys, and nothing says which one to use",
            Self::Closed(path, error) => {
                let why = bu_diag::file_error(error);
                return write!(f, "{}: {why}", path.display());
            }
            Self::Library(path) => {
                return write!(
                    f,
                    "{} is no security key: libraries are not loaded here",
                    path.display()
                );
            }
            Self::Pin => "incorrect passphrase supplied to decrypt private key",
            Self::Unknown => "the security key does not have this key",
            Self::Name => "a name that no security key takes",
            Self::There => "the security key has such a key already",
            Self::Failed(why) => return why.fmt(f),
        })
    }
}
type Done<T> = std::result::Result<T, Problem>;

/// The user, who knows the PIN, and has to touch the security key.
pub trait User {
    /// The PIN, which `again` wants after a wrong one. None ends it.
    fn pin(&mut self, again: bool) -> Option<Vec<u8>>;
    /// The security key waits for a touch from now on.
    fn touch(&mut self) {}
    /// Whether a new key may take the place of one that the security key keeps.
    fn replace(&mut self) -> bool {
        false
    }
}
/// Nobody is there to ask.
pub struct Nobody;
impl User for Nobody {
    fn pin(&mut self, _: bool) -> Option<Vec<u8>> {
        None
    }
}

/// Whoever can answer at the terminal, or in the window of a program.
pub struct Person {
    prompt: String,
    /// What to say while the security key waits for a touch.
    touch: Option<String>,
    notice: Option<Notice>,
    /// How to ask for the PIN.
    ask: fn(&str) -> Option<Secret>,
}
impl Person {
    pub fn new(prompt: String, touch: Option<String>) -> Self {
        Self {
            prompt,
            touch,
            notice: None,
            ask: |prompt| ask_or_read(prompt).ok(),
        }
    }
    /// Ask through the program for that alone, as an agent does.
    pub fn apart(self) -> Self {
        Self {
            ask: ask_apart,
            ..self
        }
    }
    /// Leave standard input alone, which is for something else.
    pub fn beside(self) -> Self {
        Self {
            ask: |prompt| ask(prompt, false).map(Secret),
            ..self
        }
    }
    /// One who signs with this key. `more` follows the kind of the key in the prompt.
    pub fn signs(key: &Key, more: &str) -> Self {
        let kind = title(key.public());
        let print = fingerprint(key.public());
        Self::new(
            format!("Enter PIN for {kind} key{more}: "),
            Some(format!("Confirm user presence for key {kind} {print}")),
        )
    }
}
impl User for Person {
    fn pin(&mut self, again: bool) -> Option<Vec<u8>> {
        self.notice = None;
        if again {
            crate::log::error("PIN incorrect");
        }
        let mut own = (self.ask)(&self.prompt)?;
        Some(std::mem::take(&mut own.0)).filter(|own| !own.is_empty())
    }
    fn touch(&mut self) {
        if self.notice.is_none() {
            self.notice = self.touch.as_deref().map(Notice::new);
        }
    }
}

fn open(path: &Path) -> Done<Token<Device>> {
    let pipe = Device::open(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Problem::Missing,
        _ => Problem::Closed(path.into(), error),
    })?;
    Ok(Token::open(pipe, Box::new(|| {}))?)
}
/// The security keys at a place.
fn paths(place: &Place) -> Done<Vec<PathBuf>> {
    let all = match place {
        Place::At(path) => vec![path.clone()],
        Place::Any => device::all().map_err(Problem::Nowhere)?,
    };
    match all.is_empty() {
        true => Err(Problem::Missing),
        false => Ok(all),
    }
}
/// The one security key at a place.
fn only(place: &Place) -> Done<Token<Device>> {
    match &paths(place)?[..] {
        [one] => open(one),
        _ => Err(Problem::Many),
    }
}
/// The security key that has a key. Only where there are several does each have to say whether it
/// does, which it says to nobody about a key that needs the PIN.
fn holder(place: &Place, application: &str, own: &Hard) -> Done<Token<Device>> {
    let all = paths(place)?;
    if let [one] = &all[..] {
        return open(one);
    }
    if own.flags & VERIFY != 0 {
        return Err(Problem::Many);
    }
    let mut why = Problem::Unknown;
    for path in all {
        // Any 32 bytes do for the question.
        let asked = open(&path).and_then(|mut token| {
            token.sign(application, &[0; 32], &own.handle, false, None)?;
            Ok(token)
        });
        match asked {
            Ok(token) => return Ok(token),
            Err(Problem::Unknown) => {}
            Err(other) => why = other,
        }
    }
    Err(why)
}
/// What proves to the security key that its user is there.
fn ticket(
    token: &mut Token<Device>,
    rights: u8,
    application: Option<&str>,
    tries: usize,
    user: &mut dyn User,
) -> Done<Ticket> {
    if token.info.knows_user() && token.info.option("pinUvAuthToken") == Some(true) {
        user.touch();
        let known = token.ticket(None, rights, application);
        // One without a PIN has no other way.
        if known.is_ok() || !token.info.has_pin() {
            return Ok(known?);
        }
    }
    for at in 0..tries {
        let mut pin = user.pin(at > 0).ok_or(Problem::Pin)?;
        let own = token.ticket(Some(&pin), rights, application);
        bu_sys::wipe(&mut pin);
        match own {
            Err(Failure::Status(status::PIN_WRONG)) => {}
            // It takes no more until it is plugged in again. The user knows why.
            Err(Failure::Status(status::PIN_PAUSED)) if at > 0 => break,
            own => return Ok(own?),
        }
    }
    Err(Problem::Pin)
}

/// The signature of a message by the security key that has the key, in the form of SSH.
pub fn sign(key: &Key, place: &Place, message: &[u8], user: &mut dyn User) -> Done<Vec<u8>> {
    let (own, name) = key
        .hard()
        .zip(application(key.public()))
        .ok_or(Problem::Unknown)?;
    let name = std::str::from_utf8(name).map_err(|_| Problem::Name)?;
    let mut token = holder(place, name, own)?;
    let touch = own.flags & TOUCH != 0;
    let mut shown = match own.flags & VERIFY != 0 {
        true => Some(ticket(&mut token, permission::SIGN, Some(name), 1, user)?),
        false => None,
    };
    let digest = hash(256, message);
    let signed = loop {
        if touch {
            user.touch();
        }
        match token.sign(name, &digest, &own.handle, touch, shown.as_ref()) {
            // Some want the PIN for each key.
            Err(Failure::Status(status::PIN_NEEDED)) if shown.is_none() => {
                shown = Some(ticket(&mut token, permission::SIGN, Some(name), 1, user)?);
            }
            signed => break signed?,
        }
    };
    let mut half = signed.signature;
    if key.kind() == Kind::SkP256 {
        let wrong = Failure::Wrong("a signature without its form");
        let (r, s) = ecdsa_signature(&half).ok_or(wrong)?;
        let mut both = Vec::new();
        both.integer(r);
        both.integer(s);
        half = both;
    }
    let mut out = Vec::new();
    out.string(key.kind().algorithms().as_bytes());
    out.string(&half);
    out.push(signed.flags);
    out.number(signed.count);
    Ok(out)
}

/// The key of a public half that a security key told.
fn held(public: &Public, application: &str, hard: Hard) -> Key {
    let mut out = Vec::new();
    let kind = match public {
        Public::Ed25519(own) => {
            out.string(Kind::SkEd25519.algorithms().as_bytes());
            out.string(own);
            Kind::SkEd25519
        }
        Public::P256(own) => {
            out.string(Kind::SkP256.algorithms().as_bytes());
            out.string(b"nistp256");
            out.string(own);
            Kind::SkP256
        }
    };
    out.string(application.as_bytes());
    Key::hardware(kind, out, hard)
}
/// A key that a security key keeps for SSH.
pub struct Kept {
    pub key: Key,
    pub application: String,
    /// The user that it was made with, if there is one.
    pub user: Vec<u8>,
}
/// All of them in the one security key. It tells them only with the PIN.
pub fn kept(place: &Place, tries: usize, user: &mut dyn User) -> Done<Vec<Kept>> {
    let mut token = only(place)?;
    let shown = ticket(&mut token, permission::LIST, None, tries, user)?;
    let all = token.kept(&shown, |name| name.starts_with(APPLICATION))?;
    let own = all.into_iter().map(|own| {
        let verify = if own.protection == 3 { VERIFY } else { 0 };
        let hard = Hard {
            flags: TOUCH | KEPT | verify,
            handle: own.handle,
            reserved: Vec::new(),
        };
        let zeros = own.user.iter().rev().take_while(|b| **b == 0).count();
        Kept {
            key: held(&own.public, &own.application, hard),
            application: own.application,
            user: own.user[..own.user.len() - zeros].to_vec(),
        }
    });
    Ok(own.collect())
}

/// What a new key is to be.
pub struct Wish<'a> {
    pub kind: Kind,
    pub application: &'a str,
    /// Up to 32 bytes, which tell the keys apart that a security key keeps for one application.
    pub user: &'a [u8],
    /// What the statement of the maker is about, if someone wants to check that.
    pub challenge: Option<&'a [u8]>,
    pub flags: u8,
}
/// The ID of a user, with zeros behind.
fn id(user: &[u8]) -> Option<[u8; 32]> {
    let mut id = [0; 32];
    id.get_mut(..user.len())?.copy_from_slice(user);
    Some(id)
}
/// Make a key in the one security key, with what its maker says about it.
pub fn make(place: &Place, wish: &Wish, user: &mut dyn User) -> Done<(Key, Vec<u8>)> {
    let mut token = only(place)?;
    let user_id = id(wish.user).ok_or(Problem::Name)?;
    let own: [u8; 32] = random().map_err(|error| Problem::Failed(error.into()))?;
    let challenge = hash(256, wish.challenge.unwrap_or(&own));
    let flags = wish.flags;
    let wants = |flag| flags & flag != 0;
    let wish = bu_fido::Wish {
        application: wish.application,
        challenge: &challenge,
        user: &user_id,
        user_name: "openssh",
        edwards: wish.kind == Kind::SkEd25519,
        kept: wants(KEPT),
        verified: wants(VERIFY),
    };
    let mut shown = None;
    if token.info.has_pin() || token.info.knows_user() || wish.verified {
        let lists = wish.kept && token.info.option("credMgmt") == Some(true);
        let rights = permission::MAKE | if lists { permission::LIST } else { 0 };
        let own = ticket(&mut token, rights, Some(wish.application), TRIES, user)?;
        if lists {
            let there = token.kept_for(&own, wish.application)?;
            if there.iter().any(|old| old.user == user_id) && !user.replace() {
                return Err(Problem::There);
            }
        }
        shown = Some(own);
    }
    user.touch();
    let made = token.make(&wish, shown.as_ref())?;
    let hard = Hard {
        flags,
        handle: made.handle,
        reserved: Vec::new(),
    };
    let key = held(&made.public, wish.application, hard);
    let mut said = Vec::new();
    said.string(b"ssh-sk-attest-v01");
    said.string(&made.certificate);
    said.string(&made.signature);
    said.string(&Value::Bytes(made.data).write());
    said.number(0);
    said.string(b"");
    Ok((key, said))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{certificate::Certificate, host, key, sealed, serve::signed, Proof};
    use bu_damage::run;
    use bu_fido::fixture::StandIn;
    use std::os::unix::net::UnixListener;

    /// Run a test with a security key that is a program behind a socket, for one kind of key.
    fn with(name: &str, change: impl FnOnce(&mut StandIn), test: impl FnOnce(&Place)) {
        let path = std::env::temp_dir().join(format!("hard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let door = UnixListener::bind(&path).unwrap();
        let mut own = StandIn::new([5; 32]);
        change(&mut own);
        std::thread::spawn(move || {
            while let Ok((socket, _)) = door.accept() {
                own.answer(socket);
            }
        });
        let place = Place::named(path.to_str().unwrap().as_bytes()).unwrap();
        test(&place);
        std::fs::remove_file(&path).unwrap();
    }
    /// A user with some PINs in mind, who counts what was asked.
    #[derive(Default)]
    struct Mind(Vec<&'static str>, usize, usize);
    impl User for Mind {
        fn pin(&mut self, _: bool) -> Option<Vec<u8>> {
            self.1 += 1;
            (!self.0.is_empty()).then(|| self.0.remove(0).into())
        }
        fn touch(&mut self) {
            self.2 += 1;
        }
    }
    fn wish(kind: Kind, flags: u8) -> Wish<'static> {
        Wish {
            kind,
            application: "ssh:test",
            user: b"me",
            challenge: None,
            flags,
        }
    }
    fn proof(key: &Key, message: &[u8], own: &[u8]) -> Option<Proof> {
        let name = key.kind().algorithms().as_bytes();
        signed(key.public(), name, message, own).ok().flatten()
    }

    #[test]
    fn a_security_key_makes_keys_and_signs_with_them() {
        with(
            "signs",
            |_| (),
            |place| {
                for kind in [Kind::SkEd25519, Kind::SkP256] {
                    for flags in [TOUCH, 0] {
                        let mut mind = Mind::default();
                        let (key, said) = make(place, &wish(kind, flags), &mut mind).unwrap();
                        assert!(said.starts_with(b"\0\0\0\x11ssh-sk-attest-v01"));
                        assert_eq!(application(key.public()), Some(&b"ssh:test"[..]));
                        // What the file has is enough to sign.
                        let text = sealed::write(&key, b"note", None).unwrap().unwrap();
                        let read = Key::read(text.as_bytes(), None).ok().unwrap();
                        assert_eq!((read.hard(), read.public()), (key.hard(), key.public()));
                        assert!(key::is_whole(key.public()) && key.private().is_none());
                        assert!(key.sign(kind.algorithms(), b"text").is_err());
                        let own = sign(&read, place, b"text", &mut mind).unwrap();
                        let touched = flags == TOUCH;
                        let want = Proof {
                            touched,
                            verified: false,
                        };
                        assert_eq!(proof(&key, b"text", &own), Some(want));
                        assert_eq!((mind.1, mind.2), (0, 1 + usize::from(touched)));
                        assert_eq!(proof(&key, b"test", &own), None);
                        // The flags and the count are signed, and nothing stands behind them.
                        let size = own.len();
                        for (at, bit) in [
                            (size - 5, TOUCH),
                            (size - 5, VERIFY),
                            (size - 1, 1),
                            (size - 9, 1),
                        ] {
                            let mut other = own.clone();
                            other[at] ^= bit;
                            assert_eq!(proof(&key, b"text", &other), None);
                        }
                        assert_eq!(proof(&key, b"text", &[&own[..], b"x"].concat()), None);
                        assert_eq!(proof(&key, b"text", &own[..size - 1]), None);
                        // One for another application is one of another key.
                        let mut other = key.public().to_vec();
                        *other.last_mut().unwrap() ^= 1;
                        assert!(!host::is_signed(&other, b"text", &own));
                    }
                }
            },
        );
    }
    #[test]
    fn a_key_that_wants_the_pin_gets_it() {
        with(
            "pin",
            |own| own.pin = Some(b"1234".to_vec()),
            |place| {
                let mut mind = Mind(vec!["9999", "1234", "1234", "1234", "9999"], 0, 0);
                let kind = Kind::SkP256;
                let (key, _) = make(place, &wish(kind, TOUCH | VERIFY | KEPT), &mut mind).unwrap();
                assert_eq!(mind.1, 2);
                let own = sign(&key, place, b"text", &mut mind).unwrap();
                let want = Proof {
                    touched: true,
                    verified: true,
                };
                assert_eq!(proof(&key, b"text", &own), Some(want));
                // It is there already, and this user does not want another in its place.
                let again = make(place, &wish(kind, TOUCH | KEPT), &mut mind);
                assert!(matches!(again, Err(Problem::There)));
                let wrong = sign(&key, place, b"text", &mut mind);
                assert!(matches!(wrong, Err(Problem::Pin)));
                assert!(matches!(
                    sign(&key, place, b"text", &mut Nobody),
                    Err(Problem::Pin)
                ));
                mind.0.push("1234");
                let all = kept(place, 1, &mut mind).unwrap();
                let [one] = &all[..] else {
                    panic!("{}", all.len())
                };
                assert_eq!(
                    (&one.application[..], &one.user[..]),
                    ("ssh:test", &b"me"[..])
                );
                assert_eq!(
                    (one.key.public(), one.key.hard()),
                    (key.public(), key.hard())
                );
            },
        );
    }
    #[test]
    fn what_is_no_security_key_is_said() {
        let named = |name: &str| Place::named(name.as_bytes());
        assert!(matches!(named("/none.so"), Err(Problem::Closed(..))));
        assert!(matches!(named("/etc/hosts"), Err(Problem::Library(_))));
        let place = named("/dev/null").unwrap();
        let made = make(&place, &wish(Kind::SkEd25519, 0), &mut Nobody);
        assert!(matches!(made, Err(Problem::Failed(_))));
    }

    /// The files and signatures of the original's ssh-keygen, from a stand-in.
    #[test]
    fn keys_and_signatures_of_the_original() {
        let text = include_str!("../tests/data/hard.txt");
        let parts: Vec<_> = text.split_inclusive("SIGNATURE-----\n").collect();
        assert_eq!(parts.len(), 4);
        for own in parts.chunks(2) {
            let own = own.concat();
            let key = Key::read(own.as_bytes(), None).ok().unwrap();
            assert_eq!(key.comment(), Some(&b"note"[..]));
            let line = own.lines().find(|line| line.starts_with("sk-")).unwrap();
            assert_eq!(key::line(line.as_bytes()).unwrap(), key.public());
            assert_eq!(key.hard().unwrap().flags, TOUCH);
            let text = sealed::write(&key, b"note", None).unwrap().unwrap();
            assert_eq!(
                Key::read(text.as_bytes(), None).ok().unwrap().hard(),
                key.hard()
            );
            let digits = own.split("SSH SIGNATURE-----\n").nth(1).unwrap();
            let digits: String = digits
                .lines()
                .take_while(|line| !line.starts_with('-'))
                .collect();
            let raw = bu_cipher::pem::decode(digits.as_bytes()).unwrap();
            let mut fields = Fields(&raw[10..]);
            assert_eq!(fields.string().unwrap(), key.public());
            for _ in 0..3 {
                fields.string().unwrap();
            }
            let signature = fields.string().unwrap();
            let mut told = b"SSHSIG".to_vec();
            told.string(b"file");
            told.string(b"");
            told.string(b"sha512");
            told.string(&hash(512, b"text"));
            let want = Proof {
                touched: true,
                verified: false,
            };
            assert_eq!(proof(&key, &told, signature), Some(want));
        }
    }
    #[test]
    fn a_certificate_has_a_key_of_a_security_key_and_is_signed_by_one() {
        with(
            "certified",
            |_| (),
            |place| {
                for kind in [Kind::SkEd25519, Kind::SkP256] {
                    let (key, _) = make(place, &wish(kind, TOUCH), &mut Nobody).unwrap();
                    let new = Certificate::new(key.public(), key.public());
                    let sign = |message: &[u8]| {
                        let made = sign(&key, place, message, &mut Nobody);
                        made.map_err(|why| io::Error::other(why.to_string()).into())
                    };
                    let whole = new.write(&[1; 32], sign).unwrap();
                    let read = Certificate::read(&whole).unwrap();
                    assert_eq!(read.key, key.public());
                    assert_eq!(read.algorithm(), Some(kind.algorithms().as_bytes()));
                    assert!(key::title(&whole).ends_with("-SK-CERT"));
                    // An agent gets both, and the certificate has to be for the key.
                    let fields = key.fields(Some(&whole)).unwrap();
                    let (own, shown) = Key::given(&mut Fields(&fields)).unwrap().unwrap();
                    assert_eq!((own.hard(), own.public()), (key.hard(), key.public()));
                    assert_eq!(shown, whole);
                    let other = make(place, &wish(kind, 0), &mut Nobody).unwrap().0;
                    let mixed = other.fields(Some(&whole)).unwrap();
                    let taken = Key::given(&mut Fields(&mixed));
                    assert!(taken.is_err() || kind == Kind::SkP256);
                }
            },
        );
    }
    #[test]
    fn damaged_keys_and_signatures() {
        with(
            "damaged",
            |_| (),
            |place| {
                for kind in [Kind::SkEd25519, Kind::SkP256] {
                    let (key, _) = make(place, &wish(kind, TOUCH), &mut Nobody).unwrap();
                    let own = sign(&key, place, b"text", &mut Nobody).unwrap();
                    let name = kind.algorithms().as_bytes();
                    run(
                        "signatures of security keys",
                        300,
                        1 << 18,
                        &[own.clone()],
                        |bytes| {
                            // Nothing else is a signature of this message.
                            let good = signed(key.public(), name, b"text", bytes).is_ok();
                            assert!(!good || bytes == own);
                        },
                    );
                    run(
                        "security keys",
                        300,
                        1 << 18,
                        &[key.public().to_vec()],
                        |bytes| {
                            assert!(
                                signed(bytes, name, b"text", &own).is_err()
                                    || bytes == key.public()
                            );
                        },
                    );
                    let fields = key.fields(None).unwrap();
                    run(
                        "fields of security keys",
                        2000,
                        1 << 18,
                        &[fields],
                        |bytes| {
                            let _ = Key::given(&mut Fields(bytes));
                        },
                    );
                }
            },
        );
    }
}
