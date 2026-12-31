//! Keys that a smart card has: one for identities by NIST SP 800-73 (`bu_card::piv`). The programs
//! speak to the card themselves, so the name of a provider is no library here, but a reader.
use super::{Key, Kind, host::rsa_hash, wire::Put};
use bu_card::{
    Fault,
    piv::{Piv, Public, Slot},
};
use bu_cipher::{
    hash,
    signature::{ecdsa_signature, pkcs1},
};
use bu_secret::Secret;
use std::{
    fmt, fs, io,
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// The provider that is the card in the reader, whichever that is.
pub const INTERNAL: &[u8] = b"internal";

/// Where the card is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// In a reader that is plugged in.
    Any,
    /// In the reader of this name, or in the one of a program at this socket.
    In(String),
}
impl Place {
    pub fn named(provider: &[u8]) -> Done<Self> {
        if provider == INTERNAL {
            return Ok(Self::Any);
        }
        let path = Path::new(bu_sys::os_str(provider));
        let text = String::from_utf8_lossy(provider);
        if !text.contains('/') {
            return Ok(Self::In(text.into_owned()));
        }
        let own = path.canonicalize();
        let own = own.and_then(|own| Ok((fs::metadata(&own)?, own)));
        match own {
            Err(error) => Err(Problem::Closed(path.into(), error)),
            Ok((there, own)) if there.file_type().is_socket() => {
                Ok(Self::In(own.to_string_lossy().into_owned()))
            }
            Ok(_) => Err(Problem::Library(path.into())),
        }
    }
    fn open(&self) -> Done<Piv> {
        let name = match self {
            Self::Any => None,
            Self::In(name) => Some(&name[..]),
        };
        // An empty reader is passed over for one with a card.
        let mut why = Fault::NoReader;
        for reader in bu_card::named(name) {
            match reader.open().and_then(|own| Piv::choose(own).map_err(|own| own.1)) {
                Ok(own) => return Ok(own),
                Err(own) if matches!(why, Fault::NoReader | Fault::Empty) => why = own,
                Err(_) => {}
            }
        }
        Err(why.into())
    }
}

/// Why there is no signature, or no key.
#[derive(Debug)]
pub enum Problem {
    Closed(PathBuf, io::Error),
    Library(PathBuf),
    /// Nobody said the PIN, or the one that was said is known to be wrong.
    Pin,
    /// The card is another one, or has another key now.
    Unknown,
    Failed(Fault),
}
impl From<Fault> for Problem {
    fn from(fault: Fault) -> Self {
        Self::Failed(fault)
    }
}
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed(path, error) => {
                write!(f, "{}: {}", path.display(), bu_diag::file_error(error))
            }
            Self::Library(path) => write!(
                f,
                "{} is no reader of smart cards: libraries are not loaded here, and \"internal\" \
                 is the card in the reader",
                path.display()
            ),
            Self::Pin => f.write_str("the card wants its PIN"),
            Self::Unknown => f.write_str("the card does not have this key"),
            Self::Failed(why) => why.fmt(f),
        }
    }
}
type Done<T> = std::result::Result<T, Problem>;

/// Which key of which card it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    place: Place,
    slot: Slot,
}

/// A PIN that somebody keeps for later. Once a card says that it is wrong, no card gets it again,
/// because one that hears a few wrong ones takes none any more.
pub struct Pin {
    own: Secret,
    wrong: AtomicBool,
}
impl Pin {
    pub fn new(own: Vec<u8>) -> Self {
        let own = Secret(own);
        Self {
            own,
            wrong: AtomicBool::new(false),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.own.is_empty()
    }
    fn say(&self) -> Option<Secret> {
        let known = !self.own.is_empty() && !self.wrong.load(Ordering::SeqCst);
        known.then(|| Secret(self.own.to_vec()))
    }
}

/// The form of SSH.
fn told(own: &Public) -> (Kind, Vec<u8>) {
    let mut out = Vec::new();
    let (kind, point) = match own {
        Public::Rsa { n, e } => {
            out.string(b"ssh-rsa");
            out.integer(e);
            out.integer(n);
            return (Kind::Rsa, out);
        }
        Public::P256(point) => (Kind::P256, point),
        Public::P384(point) => (Kind::P384, point),
    };
    let name = kind.algorithms().as_bytes();
    out.string(name);
    out.string(&name[name.len() - 8..]);
    out.string(point);
    (kind, out)
}
/// The keys of the card, each with its name. Those that are for signatures come first.
pub fn keys(place: &Place) -> Done<Vec<(Key, String)>> {
    let mut all = place.open()?.keys()?;
    all.sort_by_key(|(slot, _)| !matches!(slot.0, 0x9a | 0x9c | 0x9e));
    let own = all.into_iter().map(|(slot, own)| {
        let (kind, public) = told(&own);
        let place = place.clone();
        (
            Key::in_card(kind, public, Held { place, slot }),
            slot.title(),
        )
    });
    Ok(own.collect())
}
/// Look whether a PIN is right, which the card hears once.
pub fn check(place: &Place, pin: &Pin) -> Done<()> {
    let mut card = place.open()?;
    // One that no key waits for is not needed.
    let Some(word) = pin.say() else { return Ok(()) };
    let done = heard(&mut card, &word, Some(pin));
    card.close();
    done
}
fn heard(card: &mut Piv, word: &[u8], kept: Option<&Pin>) -> Done<()> {
    let done = card.verify(word);
    if let (Err(Fault::Wrong(_) | Fault::Blocked | Fault::Broken(_)), Some(own)) = (&done, kept) {
        own.wrong.store(true, Ordering::SeqCst);
    }
    Ok(done?)
}

/// Who knows the PIN.
pub enum Knows<'a> {
    Kept(&'a Pin),
    /// A person, who is asked for it when the card wants it.
    Asked(&'a mut dyn FnMut() -> Option<Secret>),
}
/// The signature of a message by the card that has the key, in the form of SSH.
pub fn sign(key: &Key, algorithm: &str, message: &[u8], pin: Knows) -> Done<Vec<u8>> {
    let own = key.card().ok_or(Problem::Unknown)?;
    let mut card = own.place.open()?;
    // Another card would count a PIN that is not its own.
    let there = card.certificate(own.slot).ok();
    let there = there.and_then(|raw| Public::read(&raw));
    let there = there.filter(|own| told(own).1 == key.public());
    let there = there.ok_or(Problem::Unknown)?;
    let data = match &there {
        Public::Rsa { n, .. } => {
            let bits = rsa_hash(algorithm.as_bytes());
            pkcs1(bits, &hash(bits, message), n.len())
        }
        Public::P256(_) => hash(256, message),
        Public::P384(_) => hash(384, message),
    };
    // The key for doors is for whoever has the card (part 1, section 3.1.3).
    let mut made = match own.slot.0 {
        0x9e => card.sign(own.slot, &there, &data),
        _ => Err(Fault::Locked),
    };
    if matches!(made, Err(Fault::Locked)) {
        let (word, kept) = match pin {
            Knows::Kept(own) => (own.say(), Some(own)),
            Knows::Asked(ask) => (ask(), None),
        };
        let word = word.filter(|own| !own.is_empty()).ok_or(Problem::Pin)?;
        heard(&mut card, &word, kept)?;
        made = card.sign(own.slot, &there, &data);
        card.close();
    }
    let mut half = made?;
    if key.kind() != Kind::Rsa {
        let wrong = Fault::Broken("the card's signature is none");
        let (r, s) = ecdsa_signature(&half).ok_or(wrong)?;
        let mut both = Vec::new();
        both.integer(r);
        both.integer(s);
        half = both;
    }
    let mut out = Vec::new();
    out.string(algorithm.as_bytes());
    out.string(&half);
    match super::is_signed_by(key.public(), algorithm.as_bytes(), message, &out) {
        true => Ok(out),
        false => Err(Fault::Broken("the card's signature is wrong").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_testcard::{Card, Level, Piv as Own, Reader};
    use std::{
        os::unix::net::UnixListener,
        sync::{Arc, Mutex},
        thread,
    };

    fn piv(slots: &[(u8, &str)]) -> Option<Own> {
        let mut own = Own::new();
        for (slot, kind) in slots {
            own.add(*slot, kind, "Test").unwrap();
        }
        Some(own)
    }
    fn signs(key: &Key, algorithm: &str, pin: Knows) -> Done<()> {
        // What comes back is looked at there.
        sign(key, algorithm, b"a message", pin).map(|_| ())
    }
    #[test]
    fn a_card_signs_and_hears_a_wrong_pin_once() {
        let path = std::env::temp_dir().join(format!("bu-ssh-card-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let door = UnixListener::bind(&path).unwrap();
        let mut card = Card::new();
        card.openpgp = None;
        card.piv = piv(&[
            (0x9e, "p256"),
            (0x9d, "p256"),
            (0x9c, "rsa2048"),
            (0x9a, "p384"),
        ]);
        let card = Arc::new(Mutex::new(card));
        let own = card.clone();
        thread::spawn(move || {
            loop {
                let host = door.accept().unwrap().0;
                let _ = Reader::new(Level::Long, 3072).serve(host, &own);
            }
        });
        let place = Place::named(path.as_os_str().as_encoded_bytes()).unwrap();
        let all = keys(&place).unwrap();
        let slots: Vec<_> = all
            .iter()
            .map(|(key, _)| key.card().unwrap().slot.0)
            .collect();
        assert_eq!(slots, [0x9a, 0x9c, 0x9e, 0x9d]);
        let [auth, two, door, _] = &all[..] else {
            panic!("four keys")
        };

        let good = Pin::new(b"123456".to_vec());
        check(&place, &good).unwrap();
        signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&good)).unwrap();
        for name in ["rsa-sha2-256", "rsa-sha2-512"] {
            signs(&two.0, name, Knows::Kept(&good)).unwrap();
        }
        // Whoever has the card can use this one, and nobody is asked.
        let mut never = || panic!("asked");
        signs(&door.0, "ecdsa-sha2-nistp256", Knows::Asked(&mut never)).unwrap();

        // The third wrong one would lock the card.
        let bad = Pin::new(b"654321".to_vec());
        for _ in 0..4 {
            assert!(signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&bad)).is_err());
        }
        assert!(check(&place, &bad).is_ok(), "nothing is said");
        signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&good)).unwrap();

        // Another card does not get the PIN of the first one.
        card.lock().unwrap().piv = piv(&[(0x9a, "p384")]);
        for _ in 0..4 {
            let why = signs(
                &auth.0,
                "ecdsa-sha2-nistp384",
                Knows::Asked(&mut || panic!("asked")),
            );
            assert!(matches!(why, Err(Problem::Unknown)));
        }
        fs::remove_file(&path).unwrap();
        assert!(matches!(keys(&place), Err(Problem::Failed(_))));

        // A library stays where it is.
        fs::write(&path, b"").unwrap();
        let why = Place::named(path.as_os_str().as_encoded_bytes());
        assert!(matches!(why, Err(Problem::Library(_))));
        fs::remove_file(&path).unwrap();
    }
}
