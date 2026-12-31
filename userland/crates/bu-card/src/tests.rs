//! The host's side against `bu_testcard`, which has the card's side from the same specifications
//! and no line in common with it.
use super::{
    atr::Atr,
    ccid::{Ccid, Pipe, Shape},
    device,
    openpgp::{Able, Kind, OpenPgp, Pin, Private, Public, Slot},
    piv::{self, Piv},
    Card, Fault,
};
use bu_cipher::{ec, edwards, fresh, hash, rsa, signature, x25519};
use bu_testcard::{Card as StandIn, Level, Reader};
use std::{
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

/// A reader at a socket, which goes with it.
struct Place(PathBuf, Arc<Mutex<StandIn>>);
impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
impl Place {
    fn new(card: StandIn, make: impl Fn() -> Reader + Send + 'static) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("bu-card-{}-{count}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        let door = UnixListener::bind(&path).unwrap();
        let card = Arc::new(Mutex::new(card));
        let own = card.clone();
        thread::spawn(move || {
            for stream in door.incoming().flatten() {
                let _ = make().serve(stream, &card);
            }
        });
        Self(path, own)
    }
    fn open(&self) -> Card {
        open(&self.0).unwrap()
    }
    fn openpgp(&self) -> OpenPgp {
        OpenPgp::choose(self.open()).map_err(|own| own.1).unwrap()
    }
    fn piv(&self) -> Piv {
        Piv::choose(self.open()).map_err(|own| own.1).unwrap()
    }
}
fn open(place: &std::path::Path) -> super::Result<Card> {
    device::named(place.to_str())[0].open()
}
fn usual() -> Place {
    Place::new(StandIn::new(), || Reader::new(Level::Long, 3072))
}

const P256: &[u8] = b"\x13\x2a\x86\x48\xce\x3d\x03\x01\x07";
const P384: &[u8] = b"\x12\x2b\x81\x04\x00\x22";
const ED25519: &[u8] = b"\x16\x2b\x06\x01\x04\x01\xda\x47\x0f\x01";
const CV25519: &[u8] = b"\x12\x2b\x06\x01\x04\x01\x97\x55\x01\x05\x01";

/// What a whole life of the application needs of the way to it.
fn whole(place: &Place) {
    let mut own = place.openpgp();
    assert_eq!(own.facts.version(), [3, 4]);
    assert_eq!(own.facts.number(), 0x471);
    assert_eq!(own.facts.left(), [3, 0, 3]);
    assert!(matches!(own.public(Slot::Sign), Err(Fault::Missing)));
    assert!(matches!(own.put(0x5b, b"Doe<<Jane"), Err(Fault::Locked)));
    own.verify(Pin::Admin, b"12345678").unwrap();
    own.put(0x5b, b"Doe<<Jane").unwrap();
    assert_eq!(own.holder().unwrap()[0], b"Doe<<Jane");
    // An object that takes several commands, or several blocks, both ways.
    let long: Vec<u8> = (0..1900u32).map(|n| (n * 7 >> 3) as u8).collect();
    own.put(0x0102, &long).unwrap();
    assert_eq!(own.get(0x0102).unwrap()[..], long);

    // A key of RSA that the card makes, and one that comes from outside.
    let Public::Rsa { n, e } = own.make(Slot::Sign).unwrap() else {
        panic!("no key of RSA");
    };
    let digest = hash(256, b"hello");
    let info = [
        &b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20"[..],
        &digest,
    ];
    assert!(matches!(own.sign(&info.concat()), Err(Fault::Locked)));
    own.verify(Pin::Sign, b"123456").unwrap();
    let made = own.sign(&info.concat()).unwrap();
    let key = signature::Key::Rsa(&n, &e);
    let kind = signature::Algorithm::Pkcs1(256);
    assert!(key.verifies(kind, b"hello", &made));
    assert_eq!(own.signatures().unwrap(), 1);
    // The PIN was good for one.
    assert!(own.wants(Pin::Sign));
    assert!(matches!(own.sign(&info.concat()), Err(Fault::Locked)));

    let key = fresh::Rsa::new(2048).unwrap();
    let private = Private::Rsa {
        n: &key.n,
        e: &key.e,
        p: &key.p,
        q: &key.q,
        qi: &key.qi,
        dp: &key.dp,
        dq: &key.dq,
    };
    own.import(Slot::Open, &private).unwrap();
    let Public::Rsa { n, .. } = own.public(Slot::Open).unwrap() else {
        panic!("no key of RSA");
    };
    assert_eq!(n, key.n);
    let sealed = rsa::seal(&key.n, &key.e, b"a secret").unwrap().unwrap();
    own.verify(Pin::Other, b"123456").unwrap();
    assert_eq!(&own.open(&sealed).unwrap()[..], b"a secret");
    assert_eq!(&own.open(&sealed).unwrap()[..], b"a secret");
    drop(own);
    // Another one has the same card, which knows no PIN any more.
    let mut own = place.openpgp();
    assert_eq!(own.signatures().unwrap(), 1);
    assert!(matches!(own.open(&sealed), Err(Fault::Locked)));
}
#[test]
fn a_card_with_each_reader() {
    whole(&usual());
    let small = || Reader::new(Level::Long, 300);
    whole(&Place::new(StandIn::new(), small));
    whole(&Place::new(StandIn::new(), || {
        Reader::new(Level::Short, 271)
    }));
    whole(&Place::new(StandIn::new(), || {
        Reader::new(Level::Block, 271)
    }));
    let slow = || Reader::new(Level::Block, 271).slow(true, true);
    whole(&Place::new(StandIn::new(), slow));
    let mut brief = StandIn::new();
    brief.long = false;
    whole(&Place::new(brief, || Reader::new(Level::Long, 3072)));
    let mut brief = StandIn::new();
    (brief.long, brief.plain) = (false, true);
    whole(&Place::new(brief, || Reader::new(Level::Block, 271)));
}
#[test]
fn keys_on_curves() {
    let place = usual();
    let mut own = place.openpgp();
    own.verify(Pin::Admin, b"12345678").unwrap();
    for (slot, kind) in [
        (Slot::Sign, P256),
        (Slot::Open, P384),
        (Slot::Login, ED25519),
    ] {
        own.set_kind(slot, kind).unwrap();
        assert_eq!(own.facts.kinds[slot.at()], kind);
        assert!(own.kinds().unwrap().contains(&(slot, kind.to_vec())));
    }
    let Public::Point(point) = own.make(Slot::Sign).unwrap() else {
        panic!("no point");
    };
    let digest = hash(256, b"hello");
    own.verify(Pin::Sign, b"123456").unwrap();
    let made = own.sign(&digest).unwrap();
    let (r, s) = made.split_at(32);
    assert!(ec::Name::P256.verify(&point, &digest, r, s));

    own.verify(Pin::Other, b"123456").unwrap();
    let Public::Point(point) = own.make(Slot::Login).unwrap() else {
        panic!("no point");
    };
    let made = own.login(&digest).unwrap();
    assert!(edwards::Name::Ed25519.verify(&point, &digest, &made));

    // Keys from outside, and the secret that two of them share.
    let secret = [7; 48];
    let key = ec::Name::P384.key(&secret).unwrap();
    let private = Private::Curve {
        secret: &secret,
        public: &key.public(),
    };
    own.import(Slot::Open, &private).unwrap();
    assert_eq!(own.public(Slot::Open).unwrap(), Public::Point(key.public()));
    let other = ec::Name::P384.key(&[9; 48]).unwrap();
    let shared = other.product(&key.public()).unwrap();
    assert_eq!(&own.share(&other.public()).unwrap()[..], shared);

    own.set_kind(Slot::Open, CV25519).unwrap();
    assert!(matches!(own.public(Slot::Open), Err(Fault::Missing)));
    let mut secret = [5; 32];
    let public = x25519::x25519_basepoint(&secret);
    secret.reverse();
    let private = Private::Curve {
        secret: &secret,
        public: &public,
    };
    own.import(Slot::Open, &private).unwrap();
    assert_eq!(
        own.public(Slot::Open).unwrap(),
        Public::Point(public.to_vec())
    );
    let other = x25519::x25519_basepoint(&[6; 32]);
    let shared = x25519::x25519(&[5; 32], &other);
    assert_eq!(own.share(&other).unwrap()[..], shared);
    assert_eq!(own.facts.has, Some([1, 0, 1]));
    own.renew().unwrap();
    assert_eq!(own.facts.has, Some([1, 2, 1]));
}
#[test]
fn pins_and_what_becomes_of_them() {
    let place = usual();
    let mut own = place.openpgp();
    assert!(matches!(
        own.verify(Pin::Other, b"654321"),
        Err(Fault::Wrong(Some(2)))
    ));
    assert!(own.wants(Pin::Other));
    assert!(matches!(
        own.change(Pin::Sign, b"654321", b"777777"),
        Err(Fault::Wrong(Some(1)))
    ));
    own.change(Pin::Sign, b"123456", b"777777").unwrap();
    own.verify(Pin::Other, b"777777").unwrap();
    assert_eq!(own.facts.left(), [3, 0, 3]);
    // The resetting code, once the administrator set one.
    assert!(matches!(
        own.reset(Some(b"abcdefgh"), b"123456"),
        Err(Fault::Blocked)
    ));
    own.change(Pin::Admin, b"12345678", b"87654321").unwrap();
    own.verify(Pin::Admin, b"87654321").unwrap();
    own.set_code(b"abcdefgh").unwrap();
    assert_eq!(own.count().unwrap(), [3, 3, 3]);
    assert!(matches!(
        own.reset(Some(b"abcdefgx"), b"123456"),
        Err(Fault::Wrong(Some(2)))
    ));
    own.reset(Some(b"abcdefgh"), b"123456").unwrap();
    own.reset(None, b"222222").unwrap();
    for left in [2, 1, 0] {
        let Err(Fault::Wrong(Some(own))) = own.verify(Pin::Sign, b"xxxxxx") else {
            panic!("it was right");
        };
        assert_eq!(own, left);
    }
    assert!(matches!(
        own.verify(Pin::Sign, b"222222"),
        Err(Fault::Blocked)
    ));
    own.reset(None, b"222222").unwrap();
    own.verify(Pin::Sign, b"222222").unwrap();

    // The card keeps what the PINs become.
    own.derive(Some([[1; 8], [2; 8], [3; 8]])).unwrap();
    assert_eq!(own.derives(), Some(false));
    own.verify(Pin::Other, b"123456").unwrap();
    own.change(Pin::Sign, b"123456", b"a longer one").unwrap();
    drop(own);
    let mut own = place.openpgp();
    assert_eq!(own.derives(), Some(false));
    own.verify(Pin::Other, b"a longer one").unwrap();
    own.verify(Pin::Admin, b"12345678").unwrap();
    own.derive(None).unwrap();
    own.verify(Pin::Other, b"123456").unwrap();

    own.verify(Pin::Admin, b"12345678").unwrap();
    own.put(0x5e, b"jane").unwrap();
    own.forget();
    own.erase().unwrap();
    assert_eq!(own.get(0x5e).unwrap()[..], b""[..]);
    assert_eq!(own.facts.left(), [3, 0, 3]);
    own.verify(Pin::Admin, b"12345678").unwrap();
}
#[test]
fn a_touch_and_a_reader_without_a_card() {
    let mut card = StandIn::new();
    card.touched = false;
    let place = Place::new(card, || Reader::new(Level::Long, 3072));
    let mut own = place.openpgp();
    assert!(own.facts.button && own.facts.can(Able::Kinds));
    own.verify(Pin::Admin, b"12345678").unwrap();
    own.set_kind(Slot::Sign, P256).unwrap();
    own.make(Slot::Sign).unwrap();
    own.put(0xd6, &[1, 0x20]).unwrap();
    own.verify(Pin::Sign, b"123456").unwrap();
    assert!(matches!(own.sign(&[1; 32]), Err(Fault::Untouched)));
    assert_eq!(own.random(300).unwrap().len(), 300);

    let empty = || {
        let mut own = Reader::new(Level::Long, 3072);
        own.full = false;
        own
    };
    let place = Place::new(StandIn::new(), empty);
    let own = open(&place.0);
    assert!(matches!(own, Err(Fault::Empty)));
    assert_eq!(device::named(Some("/no/such/reader")), []);
}
#[test]
fn keys_for_an_identity() {
    let mut card = StandIn::new();
    let mut own = bu_testcard::Piv::new();
    for (slot, kind) in [
        (0x9a, "p256"),
        (0x9c, "rsa2048"),
        (0x9e, "p384"),
        (0x82, "rsa1024"),
    ] {
        own.add(slot, kind, "Jane").unwrap();
    }
    card.piv = Some(own);
    let place = Place::new(card, || Reader::new(Level::Short, 271));
    let mut own = place.piv();
    assert_eq!(own.serial(), "101112131415161718191a1b1c1d1e1f");
    let keys = own.keys().unwrap();
    let slots: Vec<u8> = keys.iter().map(|own| own.0 .0).collect();
    assert_eq!(slots, [0x9a, 0x9c, 0x9e, 0x82]);
    let digest = hash(256, b"hello");
    let info = signature::pkcs1(256, &digest, 256);
    let check = |key: &piv::Public, made: &[u8]| match key {
        piv::Public::Rsa { n, e } => {
            let kind = signature::Algorithm::Pkcs1(256);
            signature::Key::Rsa(n, e).verifies(kind, b"hello", made)
        }
        piv::Public::P256(point) => {
            let (r, s) = signature::ecdsa_signature(made).unwrap();
            ec::Name::P256.verify(point, &digest, r, s)
        }
        piv::Public::P384(point) => {
            let (r, s) = signature::ecdsa_signature(made).unwrap();
            ec::Name::P384.verify(point, &digest, r, s)
        }
    };
    // The key for doors needs no PIN, and the one for signatures needs one each time.
    let (slot, key) = &keys[2];
    let made = own.sign(*slot, key, &digest).unwrap();
    assert!(check(key, &made));
    let (slot, key) = &keys[0];
    assert!(matches!(own.sign(*slot, key, &digest), Err(Fault::Locked)));
    assert!(matches!(own.verify(b"12"), Err(Fault::Broken(_))));
    assert_eq!(own.left().unwrap(), Some(3));
    assert!(matches!(own.verify(b"654321"), Err(Fault::Wrong(Some(2)))));
    own.verify(b"123456").unwrap();
    assert_eq!(own.left().unwrap(), None);
    assert!(check(key, &own.sign(*slot, key, &digest).unwrap()));
    let (slot, key) = &keys[1];
    assert!(matches!(own.sign(*slot, key, &info), Err(Fault::Locked)));
    own.verify(b"123456").unwrap();
    assert!(check(key, &own.sign(*slot, key, &info).unwrap()));
    assert!(matches!(own.sign(*slot, key, &info), Err(Fault::Locked)));
    own.close();
    assert_eq!(own.left().unwrap(), Some(3));
    drop(own);
    // The other application is still there, and a card without this one says so.
    let own = OpenPgp::choose(place.open());
    assert!(own.is_ok());
    drop(own);
    let own = Piv::choose(usual().open());
    assert!(matches!(own, Err((_, Fault::NoApplication))));
}
/// A PIN never goes to another card than the one that somebody chose.
#[test]
fn another_card_hears_no_pin() {
    let place = usual();
    let mut own = place.openpgp();
    let change = |number| {
        let mut card = place.1.lock().unwrap();
        card.openpgp.as_mut().unwrap().number = number;
    };
    change([0xff, 0xfe, 0, 0, 4, 0x72]);
    let gone = |done: super::Result<()>| matches!(done, Err(Fault::Gone));
    assert!(gone(own.verify(Pin::Sign, b"654321")));
    assert!(gone(own.verify(Pin::Admin, b"87654321")));
    assert!(gone(own.change(Pin::Sign, b"654321", b"777777")));
    assert!(gone(own.reset(None, b"777777")) && gone(own.renew()));
    assert_eq!(own.count().unwrap(), [3, 0, 3]);
    change([0xff, 0xfe, 0, 0, 4, 0x71]);
    own.verify(Pin::Sign, b"123456").unwrap();
    drop(own);

    place.1.lock().unwrap().piv = Some(bu_testcard::Piv::new());
    let mut own = place.piv();
    let mut card = place.1.lock().unwrap();
    card.piv.as_mut().unwrap().number(&[7; 16]);
    drop(card);
    assert!(gone(own.verify(b"654321")));
    assert_eq!(own.left().unwrap(), Some(3));
}
#[test]
fn kinds_of_keys() {
    for raw in [
        P256,
        CV25519,
        &[1, 8, 0, 0, 32, 3],
        &[0x13, 0x2b, 0x81, 4, 0, 0x22, 0xff],
    ] {
        assert_eq!(Kind::read(raw).unwrap().raw(), raw);
    }
    assert_eq!(Kind::read(&[1, 8]), None);
    assert_eq!(Kind::read(&[0x13]), None);
    assert_eq!(Kind::read(&[]), None);
}

/// What a reader sends, from a socket or from a tape.
struct Tape {
    from: Option<UnixStream>,
    text: Arc<Mutex<Vec<u8>>>,
    at: usize,
}
impl Pipe for Tape {
    fn send(&mut self, message: &mut [u8]) -> io::Result<()> {
        self.from
            .as_mut()
            .map_or(Ok(()), |own| own.write_all(message))
    }
    fn receive(&mut self, room: &mut [u8], missing: usize, _: Duration) -> io::Result<usize> {
        let mut text = self.text.lock().unwrap();
        if let Some(own) = &mut self.from {
            let size = own.read(&mut room[..missing])?;
            text.extend(&room[..size]);
            return Ok(size);
        }
        let size = missing.min(text.len() - self.at);
        room[..size].copy_from_slice(&text[self.at..self.at + size]);
        self.at += size;
        if size == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(size)
    }
}
/// Everything that asks a card for something, whatever comes of it.
fn all_of_it(level: Level, tape: Tape) {
    let shape = Shape::read(&bu_testcard::descriptor(level, 271)).unwrap();
    let link = Box::new(Ccid::new(Box::new(tape), shape));
    let Ok(card) = Card::start(link, "tape".into()) else {
        return;
    };
    let card = match OpenPgp::choose(card) {
        Ok(mut own) => {
            let _ = (own.holder(), own.signatures(), own.kinds(), own.get(0x5f50));
            let _ = (own.public(Slot::Sign), own.certificate(Slot::Open));
            let _ = (
                own.verify(Pin::Other, b"123456"),
                own.share(&[4; 65]),
                own.random(9),
            );
            own.card
        }
        Err(own) => own.0,
    };
    if let Ok(mut own) = Piv::choose(card) {
        if let Some((slot, key)) = own.keys().ok().and_then(|own| own.into_iter().next()) {
            let _ = (
                own.left(),
                own.verify(b"123456"),
                own.sign(slot, &key, &[7; 32]),
            );
        }
    }
}
/// The descriptors of a device whose configurations have these values. The first has a reader at
/// interface 0, and each further one has it at the next interface and the next pipes.
fn reader_in(values: &[u8]) -> Vec<u8> {
    let mut raw = vec![18, 1, 0, 2, 0, 0, 0, 64, 0x50, 0x10, 7, 4, 0, 1, 1, 2, 3, 1];
    raw[17] = values.len() as u8;
    for (at, value) in (0..).zip(values) {
        raw.extend([9, 2, 0x5d, 0, 1, *value, 0, 0x80, 50]);
        raw.extend([9, 4, at, 0, 3, 11, 0, 0, 0]);
        raw.extend(bu_testcard::descriptor(Level::Long, 3072));
        raw.extend([7, 5, 0x81 + at, 2, 64, 0, 0, 7, 5, 2 + at, 2, 64, 0, 0]);
        raw.extend([7, 5, 0x83, 3, 8, 0, 32]);
    }
    raw
}
#[test]
fn only_the_configuration_in_use_has_the_reader() {
    let two = reader_in(&[1, 7]);
    let (first, second) = (device::interfaces(&two, 1), device::interfaces(&two, 7));
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_eq!(first, device::interfaces(&reader_in(&[1]), 1));
    assert_ne!(first, second);
    // One that no configuration has, and that of a device without one.
    assert!(device::interfaces(&two, 2).is_empty());
    assert!(device::interfaces(&two, 0).is_empty());
    // A keyboard in use, and a reader in the other configuration.
    let mut other = reader_in(&[1, 2]);
    other[18 + 9 + 5] = 3;
    assert!(device::interfaces(&other, 1).is_empty());
    assert_eq!(device::interfaces(&other, 2).len(), 1);
}
#[test]
fn damaged() {
    for level in [Level::Short, Level::Block] {
        let mut card = StandIn::new();
        let mut own = bu_testcard::Piv::new();
        own.add(0x9a, "p256", "Jane").unwrap();
        card.piv = Some(own);
        let (mut host, reader) = UnixStream::pair().unwrap();
        thread::spawn(move || Reader::new(level, 271).serve(reader, &Mutex::new(card)));
        host.read_exact(&mut [0; Shape::SIZE]).unwrap();
        let text = Arc::new(Mutex::new(Vec::new()));
        let tape = |from, text| Tape { from, text, at: 0 };
        all_of_it(level, tape(Some(host), text.clone()));
        let good = text.lock().unwrap().clone();
        assert!(good.len() > 1000);
        bu_damage::run("bu-card", 20_000, 4 << 20, &[good], |raw| {
            all_of_it(level, tape(None, Arc::new(Mutex::new(raw.to_vec()))));
        });
    }
    let hello = [
        &[0x3b, 0x8a, 0x81, 0x31, 0xfe, 0x45][..],
        &[0, 0x31, 0x84, 0x73, 0xc0, 1, 0xe0, 5, 0x90, 0, 0x5a],
    ];
    let device = reader_in(&[1]);
    assert_eq!(device::interfaces(&device, 1).len(), 1);
    bu_damage::run(
        "bu-card",
        200_000,
        1 << 20,
        &[hello.concat(), device],
        |raw| {
            let _ = Atr::read(raw).map(|own| own.history().len());
            device::interfaces(raw, 1);
            piv::Public::read(raw);
        },
    );
}
