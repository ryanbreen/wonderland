use super::{
    fixture::StandIn,
    hid::{command, reports, Pipe, Report},
    permission, status, Failure, Public, Signed, Token, Wish,
};
use bu_cipher::{ec, edwards, hash, signature::ecdsa_signature};
use std::{cell::RefCell, collections::VecDeque, io, rc::Rc, time::Duration};

/// The way to a stand-in.
struct Wire(Rc<RefCell<StandIn>>, VecDeque<Report>);
impl Pipe for Wire {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        self.1.extend(self.0.borrow_mut().take(report));
        Ok(())
    }
    fn receive(&mut self, _: Duration) -> io::Result<Option<Report>> {
        self.1
            .pop_front()
            .map(Some)
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}
fn open(key: &Rc<RefCell<StandIn>>) -> (Token<Wire>, Rc<RefCell<u32>>) {
    let waits = Rc::new(RefCell::new(0));
    let seen = waits.clone();
    let wire = Wire(key.clone(), VecDeque::new());
    let token = Token::open(wire, Box::new(move || *seen.borrow_mut() += 1)).unwrap();
    (token, waits)
}
fn wish(edwards: bool) -> Wish<'static> {
    Wish {
        application: "ssh:",
        challenge: &[3; 32],
        user: b"one",
        user_name: "name",
        edwards,
        kept: false,
        verified: false,
    }
}
/// Whether a signature is good (WebAuthn, section 6.5.5 for its form).
fn good(public: &Public, signed: &Signed, digest: &[u8]) -> bool {
    let name = hash(256, b"ssh:");
    let text = [
        &name[..],
        &[signed.flags],
        &signed.count.to_be_bytes(),
        digest,
    ]
    .concat();
    match public {
        Public::Ed25519(own) => edwards::Name::Ed25519.verify(own, &text, &signed.signature),
        Public::P256(own) => {
            let (r, s) = ecdsa_signature(&signed.signature).unwrap();
            ec::Name::P256.verify(own, &hash(256, &text), r, s)
        }
    }
}
fn status<T: std::fmt::Debug>(done: Result<T, Failure>) -> u8 {
    match done {
        Err(Failure::Status(own)) => own,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_key_signs_for_its_application_alone() {
    let key = Rc::new(RefCell::new(StandIn::new([1; 32])));
    let (mut token, waits) = open(&key);
    assert!(!token.info.has_pin());
    for edwards in [true, false] {
        let made = token.make(&wish(edwards), None).unwrap();
        assert_eq!(made.flags, 0x41);
        let digest = hash(256, b"text");
        let signed = token
            .sign("ssh:", &digest, &made.handle, true, None)
            .unwrap();
        assert_eq!(signed.flags, 1);
        assert!(good(&made.public, &signed, &digest));
        assert!(!good(&made.public, &signed, &hash(256, b"test")));
        // The question whether the key is here needs no touch, and no answer to it is a login.
        let before = *waits.borrow();
        let asked = token
            .sign("ssh:", &digest, &made.handle, false, None)
            .unwrap();
        assert_eq!((asked.flags, *waits.borrow()), (0, before));
        let other = token.sign("ssh:x", &digest, &made.handle, true, None);
        assert_eq!(status(other), status::NO_CREDENTIALS);
    }
    assert_eq!(*waits.borrow(), 6);
    key.borrow_mut().touched = false;
    assert_eq!(status(token.make(&wish(true), None)), status::NOT_TOUCHED);
}
#[test]
fn a_pin_opens_what_needs_it() {
    for old in [false, true] {
        let key = Rc::new(RefCell::new(StandIn::new([1; 32])));
        key.borrow_mut().pin = Some(b"1234".to_vec());
        key.borrow_mut().old = old;
        let (mut token, _) = open(&key);
        assert!(token.info.has_pin());
        assert_eq!(status(token.make(&wish(true), None)), status::PIN_NEEDED);
        let bad = token.ticket(Some(b"1235"), permission::MAKE, Some("ssh:"));
        assert_eq!(status(bad.map(drop)), status::PIN_WRONG);
        let ticket = token
            .ticket(Some(b"1234"), permission::MAKE, Some("ssh:"))
            .unwrap();
        let wish = Wish {
            kept: true,
            verified: true,
            ..wish(true)
        };
        let made = token.make(&wish, Some(&ticket)).unwrap();
        assert_eq!(made.flags, 0xc5);
        let digest = hash(256, b"text");
        let bare = token.sign("ssh:", &digest, &made.handle, true, None);
        assert_eq!(status(bare), status::NO_CREDENTIALS);
        if !old {
            // The ticket is for something else.
            let other = token.sign("ssh:", &digest, &made.handle, true, Some(&ticket));
            assert_eq!(status(other), status::PIN_REFUSED);
        }
        let ticket = token
            .ticket(Some(b"1234"), permission::SIGN, Some("ssh:"))
            .unwrap();
        let signed = token
            .sign("ssh:", &digest, &made.handle, true, Some(&ticket))
            .unwrap();
        assert_eq!(signed.flags, 5);
        assert!(good(&made.public, &signed, &digest));

        let ticket = token.ticket(Some(b"1234"), permission::MAKE, None).unwrap();
        for (application, user) in [("ssh:", &b"two"[..]), ("web", b"one"), ("ssh:b", b"one")] {
            let wish = super::Wish {
                application,
                user,
                kept: true,
                ..self::wish(false)
            };
            token.make(&wish, Some(&ticket)).unwrap();
        }
        let ticket = token.ticket(Some(b"1234"), permission::LIST, None).unwrap();
        let kept = token.kept(&ticket, |own| own.starts_with("ssh:")).unwrap();
        let kept: Vec<_> = kept
            .iter()
            .map(|own| (&own.application[..], &own.user[..], own.protection))
            .collect();
        let want = [
            ("ssh:", &b"one"[..], 3),
            ("ssh:", b"two", 2),
            ("ssh:b", b"one", 2),
        ];
        assert_eq!(kept, want);
    }
}

/// A key that says what a test wants.
struct Script(Vec<Report>, usize);
impl Pipe for Script {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        // The nonce is new each time, and its answer has it.
        if report[4] == command::INIT {
            if let Some(first) = self.0.first_mut() {
                first[7..15].copy_from_slice(&report[7..15]);
            }
        }
        Ok(())
    }
    fn receive(&mut self, _: Duration) -> io::Result<Option<Report>> {
        self.1 += 1;
        let own = self.0.get(self.1 - 1);
        own.map(|own| Some(*own))
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}
#[test]
fn damaged_answers() {
    // What a good key says to all of it is the start.
    struct Tape(Wire, Rc<RefCell<Vec<u8>>>);
    impl Pipe for Tape {
        fn send(&mut self, report: &Report) -> io::Result<()> {
            self.0.send(report)
        }
        fn receive(&mut self, wait: Duration) -> io::Result<Option<Report>> {
            let own = self.0.receive(wait)?;
            self.1.borrow_mut().extend(own.iter().flatten());
            Ok(own)
        }
    }
    fn all(pipe: impl Pipe) -> Result<(), Failure> {
        let mut token = Token::open(pipe, Box::new(|| {}))?;
        let made = token.make(&wish(true), None)?;
        token.sign("ssh:", &[4; 32], &made.handle, true, None)?;
        let ticket = token.ticket(Some(b"1234"), permission::LIST, None)?;
        token.kept(&ticket, |_| true).map(drop)
    }
    let key = Rc::new(RefCell::new(StandIn::new([1; 32])));
    let tape = Rc::new(RefCell::new(Vec::new()));
    let made = all(Tape(Wire(key, VecDeque::new()), tape.clone()));
    assert_eq!(status(made), status::PIN_MISSING);
    let good = vec![tape.borrow().clone()];
    // The curve makes a table that stays when it has had some use. That is no memory for an answer.
    for _ in 0..20 {
        bu_cipher::ec::Name::P256.secret(&[1; 80]).public();
    }
    bu_damage::run("answers", 5_000, 200_000, &good, |bytes| {
        let script = bytes.as_chunks::<64>().0.to_vec();
        let _ = all(Script(script, 0));
    });
}
#[test]
fn a_busy_key_is_asked_again() {
    let mut say = reports([0xff; 4], command::INIT, &[0; 17]);
    say[0][15..19].copy_from_slice(&[0, 0, 0, 9]);
    say[0][23] = 4;
    let own = [0, 0, 0, 9];
    say.extend(reports(own, command::ERROR, &[6]));
    // Something for another program comes between.
    say.extend(reports([1; 4], command::CBOR, &[1]));
    say.extend(reports(own, command::KEEPALIVE, &[1]));
    say.extend(reports(own, command::CBOR, &[0, 0xa1, 1, 0x81, 0x61, b'x']));
    let token = Token::open(Script(say, 0), Box::new(|| {})).unwrap();
    assert_eq!(token.info.versions, ["x"]);
}
