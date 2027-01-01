//! Keys that a smart card has: one for identities by NIST SP 800-73 (`bu_card::piv`). The programs
//! speak to the card themselves, so the name of a provider is no library here, but a reader.
use super::{host::rsa_hash, wire::Put, Key, Kind};
use bu_card::{
    piv::{Piv, Public, Slot, Which},
    Fault,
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
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::Duration,
};

/// The provider that is the card in the reader, whichever that is.
pub const INTERNAL: &[u8] = b"internal";

/// How long another program may have the reader first.
const TURN: Duration = Duration::from_secs(20);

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
        let open = || {
            let mut why = Fault::NoReader;
            for reader in bu_card::named(name) {
                match reader
                    .open()
                    .and_then(|own| Piv::choose(own).map_err(|own| own.1))
                {
                    Ok(own) => return Ok(own),
                    Err(Fault::Busy) => why = Fault::Busy,
                    Err(own) if matches!(why, Fault::NoReader | Fault::Empty) => why = own,
                    Err(_) => {}
                }
            }
            Err(why)
        };
        Ok(bu_card::patient(TURN, open)?)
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

/// A PIN that somebody keeps for later. It is for one card, the first one that is there when it is
/// needed, and one without a number is that only until it starts again. Once that says that it is wrong, it does not get it again, because a card that hears a
/// few wrong ones takes none any more.
pub struct Pin {
    own: Secret,
    card: OnceLock<Which>,
    wrong: AtomicBool,
}
impl Pin {
    pub fn new(own: Vec<u8>) -> Self {
        let own = Secret(own);
        Self {
            own,
            card: OnceLock::new(),
            wrong: AtomicBool::new(false),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.own.is_empty()
    }
    fn is_for(&self, card: &Piv) -> bool {
        *self.card.get_or_init(|| card.which.clone()) == card.which
    }
    /// The PIN, if there is one that this card can hear.
    fn say(&self, card: &Piv) -> Option<&[u8]> {
        let known = !self.own.is_empty() && !self.wrong.load(Ordering::SeqCst);
        (known && self.is_for(card)).then_some(&self.own[..])
    }
    fn tell(&self, card: &mut Piv) -> Done<()> {
        let word = self.say(card).ok_or(Problem::Pin)?;
        let done = card.verify(word);
        if let Err(Fault::Wrong(_) | Fault::Blocked | Fault::Broken(_)) = done {
            self.wrong.store(true, Ordering::SeqCst);
        }
        Ok(done?)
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
    listed(&mut place.open()?, place)
}
fn listed(card: &mut Piv, place: &Place) -> Done<Vec<(Key, String)>> {
    let mut all = card.keys()?;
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
/// The keys of the card that a PIN is for, which hears it once. Without one, nobody looks.
pub fn checked(place: &Place, pin: &Pin) -> Done<Vec<(Key, String)>> {
    let mut card = place.open()?;
    if !pin.is_empty() {
        let done = pin.tell(&mut card);
        card.close();
        done?;
    }
    listed(&mut card, place)
}

/// Who knows the PIN.
pub enum Knows<'a> {
    Kept(&'a Pin),
    /// A person, who is asked for it when the card wants it. It is kept for the next time.
    Asked(&'a mut Option<Pin>, &'a mut dyn FnMut() -> Option<Secret>),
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
        let pin = match pin {
            Knows::Kept(own) => own,
            Knows::Asked(kept, ask) => {
                // The one of another card is no use here.
                kept.take_if(|own| !own.is_for(&card));
                match kept {
                    Some(own) => own,
                    None => kept.insert(Pin {
                        own: ask().ok_or(Problem::Pin)?,
                        card: OnceLock::new(),
                        wrong: AtomicBool::new(false),
                    }),
                }
            }
        };
        pin.tell(&mut card)?;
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
    const P384: &str = "ecdsa-sha2-nistp384";
    /// A reader at a socket, which serves one program at a time.
    fn reader(name: &str, card: &Arc<Mutex<Card>>) -> (PathBuf, Place) {
        let name = format!("bu-ssh-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_file(&path);
        let door = UnixListener::bind(&path).unwrap();
        let own = card.clone();
        thread::spawn(move || loop {
            let host = door.accept().unwrap().0;
            let _ = Reader::new(Level::Long, 3072).serve(host, &own);
        });
        let place = Place::named(path.as_os_str().as_encoded_bytes()).unwrap();
        (path, place)
    }
    #[test]
    fn a_pin_is_for_one_card() {
        let mut card = Card::new();
        card.openpgp = None;
        card.piv = piv(&[(0x9a, "p384")]);
        let card = Arc::new(Mutex::new(card));
        let (path, place) = reader("two", &card);
        let number = |own: u8| {
            let mut card = card.lock().unwrap();
            card.piv.as_mut().unwrap().number(&[own; 16]);
        };
        let kept = Pin::new(b"123456".to_vec());
        let all = checked(&place, &kept).unwrap();
        let key = &all[0].0;
        // A second card with the same key.
        number(2);
        let why = signs(key, P384, Knows::Kept(&kept));
        assert!(matches!(why, Err(Problem::Pin)));
        let mut asked = Vec::new();
        let mut pin = None;
        for (own, word) in [(2, "123456"), (2, "654321"), (3, "654321"), (3, "123456")] {
            number(own);
            let mut ask = || {
                asked.push(own);
                Some(Secret(word.into()))
            };
            let done = signs(key, P384, Knows::Asked(&mut pin, &mut ask));
            assert_eq!(done.is_ok(), own == 2, "{own}");
        }
        assert_eq!(asked, [2, 3], "once for each card, whatever it said");
        fs::remove_file(&path).unwrap();
    }
    #[test]
    fn a_pin_for_a_card_without_a_number_is_for_one_start() {
        for zeros in [false, true] {
            let mut card = Card::new();
            card.openpgp = None;
            card.piv = piv(&[(0x9a, "p384")]);
            let own = card.piv.as_mut().unwrap();
            match zeros {
                true => own.number(&[0; 16]),
                false => own.nameless(),
            }
            let card = Arc::new(Mutex::new(card));
            let (path, place) = reader("nameless", &card);
            let kept = Pin::new(b"123456".to_vec());
            let all = checked(&place, &kept).unwrap();
            let key = &all[0].0;
            // Another card with the same key has another PIN.
            let other = |digits| card.lock().unwrap().piv.as_mut().unwrap().pin(digits);
            let left = || card.lock().unwrap().piv.as_ref().unwrap().left();
            other(b"654321");
            let why = signs(key, P384, Knows::Kept(&kept));
            assert!(matches!(why, Err(Problem::Pin)));
            let (mut pin, mut count) = (None, 0);
            for word in ["654321", "654321", "123456"] {
                if word == "123456" {
                    other(b"123456");
                }
                let mut ask = || {
                    count += 1;
                    Some(Secret(word.into()))
                };
                signs(key, P384, Knows::Asked(&mut pin, &mut ask)).unwrap();
                assert_eq!(left(), 3);
            }
            assert_eq!(count, 3, "nobody knows whether it is the same card");
            fs::remove_file(&path).unwrap();
        }
    }
    #[test]
    fn two_programs_and_one_card() {
        let mut card = Card::new();
        card.openpgp = None;
        card.piv = piv(&[(0x9e, "p384")]);
        let card = Arc::new(Mutex::new(card));
        let (path, place) = reader("busy", &card);
        let key = keys(&place).unwrap().remove(0).0;
        // For longer than a reader is waited for.
        let other = place.open().unwrap();
        let wait = thread::spawn(move || {
            thread::sleep(Duration::from_secs(6));
            drop(other);
        });
        let mut none = || None;
        signs(&key, P384, Knows::Asked(&mut None, &mut none)).unwrap();
        wait.join().unwrap();
        fs::remove_file(&path).unwrap();
    }
    #[test]
    fn a_card_signs_and_hears_a_wrong_pin_once() {
        let mut card = Card::new();
        card.openpgp = None;
        card.piv = piv(&[
            (0x9e, "p256"),
            (0x9d, "p256"),
            (0x9c, "rsa2048"),
            (0x9a, "p384"),
        ]);
        let card = Arc::new(Mutex::new(card));
        let (path, place) = reader("card", &card);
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
        checked(&place, &good).unwrap();
        signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&good)).unwrap();
        for name in ["rsa-sha2-256", "rsa-sha2-512"] {
            signs(&two.0, name, Knows::Kept(&good)).unwrap();
        }
        // Whoever has the card can use this one, and nobody is asked.
        let mut never = || panic!("asked");
        signs(
            &door.0,
            "ecdsa-sha2-nistp256",
            Knows::Asked(&mut None, &mut never),
        )
        .unwrap();

        // The third wrong one would lock the card.
        let bad = Pin::new(b"654321".to_vec());
        for _ in 0..4 {
            assert!(signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&bad)).is_err());
        }
        assert!(
            matches!(checked(&place, &bad), Err(Problem::Pin)),
            "nothing is said"
        );
        signs(&auth.0, "ecdsa-sha2-nistp384", Knows::Kept(&good)).unwrap();

        // Another card does not get the PIN of the first one.
        card.lock().unwrap().piv = piv(&[(0x9a, "p384")]);
        for _ in 0..4 {
            let why = signs(
                &auth.0,
                "ecdsa-sha2-nistp384",
                Knows::Asked(&mut None, &mut || panic!("asked")),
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
