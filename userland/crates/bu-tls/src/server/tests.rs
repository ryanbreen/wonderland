use super::*;
use crate::{cert, fixture};
use std::cell::RefCell;
mod old;

/// The one site of a server, for any name but "none.test".
struct One(Rc<Site>);
impl Sites for One {
    fn site(&self, name: Option<&[u8]>) -> Option<Rc<Site>> {
        (name != Some(b"none.test")).then(|| Rc::clone(&self.0))
    }
}
/// The other end of a client, in the same thread.
struct Peer {
    server: Server,
    sites: One,
    failure: Option<Failure>,
    /// What the client sent, and what it got.
    came: Vec<u8>,
    sent: Vec<u8>,
}
struct End<'a>(&'a RefCell<Peer>);
impl Read for End<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let peer = &mut *self.0.borrow_mut();
        let own = &mut peer.server.out;
        let size = own.len().min(out.len());
        out[..size].copy_from_slice(&own[..size]);
        peer.sent.extend(own.drain(..size));
        Ok(size)
    }
}
impl Write for End<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let peer = &mut *self.0.borrow_mut();
        peer.came.extend(data);
        // In two parts, as a network may have it.
        for part in data.chunks(data.len() / 2 + 1) {
            if let Err(failure) = peer.server.take(part, &peer.sites) {
                peer.failure = Some(failure);
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn peer(site: Site) -> RefCell<Peer> {
    RefCell::new(Peer {
        server: Server::default(),
        sites: One(Rc::new(site)),
        failure: None,
        came: Vec::new(),
        sent: Vec::new(),
    })
}
fn curved() -> Rc<Identity> {
    Rc::new(Identity::read(&fixture::identity(), &fixture::key()).unwrap())
}
fn rsa() -> Rc<Identity> {
    Rc::new(fixture::rsa().unwrap())
}
fn both() -> Site {
    let mut site = Site::new(vec![(rsa(), None), (curved(), None)]);
    site.protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let field = dh::Secret::numbered(14).unwrap();
    site.field = Some(field.field().map(<[u8]>::to_vec));
    site
}
fn settings<'a>() -> Settings<'a> {
    Settings {
        trust: Trust::Anyone,
        protocols: &[b"http/1.1"],
        ..Settings::default()
    }
}
/// Exchange a few bytes both ways.
fn talk(peer: &RefCell<Peer>, settings: &Settings) -> io::Result<()> {
    let mut client = Client::connect(End(peer), b"localhost", settings)?;
    client.write_all(b"question")?;
    client.flush()?;
    assert_eq!(peer.borrow().server.plain, b"question");
    let long = vec![7; 40_000];
    peer.borrow_mut().server.send(&long, 10_000)?;
    let mut answer = vec![0; long.len()];
    client.read_exact(&mut answer)?;
    assert_eq!(answer, long);
    assert_eq!(client.protocol(), Some(&b"http/1.1"[..]));
    // Both sides draw the same keys, of any size, and TLS 1.2 has none here.
    let draw = |own: &Exporter| {
        (
            own.key("EXPORTER-a", b"b", 100),
            own.key("EXPORTER-a", b"c", 32),
        )
    };
    let theirs = peer.borrow().server.agreed.exporter.as_ref().map(draw);
    let own = client.exporter().map(draw);
    assert_eq!(own, theirs);
    assert_eq!(own.is_some(), client.version() == Version::Tls13);
    assert!(own.is_none_or(|(one, other)| one.len() == 100 && one[..32] != other));
    client.keep();
    peer.borrow_mut().server.close();
    assert_eq!(client.read(&mut [0; 9])?, 0);
    Ok(())
}

#[test]
fn each_suite_and_each_group() {
    let older = OLDER
        .iter()
        .filter(|suite| !matches!(suite.by, By::Password | By::PasswordRsa));
    for suite in MODERN.iter().chain(older) {
        let peer = peer(Site {
            suites: vec![suite.id],
            ..both()
        });
        let own = Settings {
            suites: &[suite.id],
            newest: match suite.id >> 8 {
                0x13 => Version::Tls13,
                _ => Version::Tls12,
            },
            ..settings()
        };
        if let Err(error) = talk(&peer, &own) {
            panic!("{:?}: {error}", names::suite(suite.id));
        }
        let peer = peer.borrow();
        assert_eq!(peer.server.agreed.suite, suite.id);
        assert_eq!(peer.failure, None);
    }
    // The client has halves for the first two alone, so the others need a retry.
    for (group, newest) in [
        (exchange::HYBRID, Version::Tls13),
        (29, Version::Tls13),
        (23, Version::Tls13),
        (24, Version::Tls13),
        (24, Version::Tls12),
    ] {
        let site = Site {
            groups: vec![group],
            ..both()
        };
        let peer = peer(site);
        talk(
            &peer,
            &Settings {
                newest,
                ..settings()
            },
        )
        .unwrap();
        assert_eq!(peer.borrow().server.agreed.group, group);
    }
}

/// A client can say that it sends nothing more, and still wait for its answer.
#[test]
fn an_answer_behind_the_end_of_the_client() {
    for newest in [Version::Tls13, Version::Tls12] {
        let peer = peer(both());
        let own = Settings {
            newest,
            ..settings()
        };
        let mut client = Client::connect(End(&peer), b"localhost", &own).unwrap();
        client.write_all(b"question").unwrap();
        client.flush().unwrap();
        drop(client);
        let peer = &mut *peer.borrow_mut();
        assert_eq!(peer.server.plain, b"question");
        assert!(peer.server.is_open() && peer.server.is_over());
        peer.server.out.clear();
        peer.server.send(b"answer", 9).unwrap();
        assert_eq!(peer.server.out[0], 23);
        assert_eq!(peer.failure, None);
    }
}

/// The curve of the first certificate, P-521, is one that the client lacks.
#[test]
fn a_certificate_on_another_curve() {
    let all = include_str!("../../tests/data/keys.pem");
    let mut all = all.split_inclusive("-----END PRIVATE KEY-----\n");
    let large = all.nth(2).unwrap().as_bytes();
    let large = Rc::new(Identity::read(large, large).unwrap());
    let site = || {
        let mut site = Site::new(vec![(Rc::clone(&large), None), (curved(), None)]);
        site.protocols = both().protocols;
        site
    };
    for (groups, first) in [(&[P256][..], false), (&[P256, 25], true)] {
        let peer = peer(site());
        let own = Settings {
            newest: Version::Tls12,
            groups,
            ..settings()
        };
        Client::connect(End(&peer), b"localhost", &own).unwrap();
        // TLS 1.2 sends the certificate as it is.
        let shown = [&large, &curved()][usize::from(!first)].chain[0].clone();
        let sent = &peer.borrow().sent;
        assert!(sent.windows(shown.len()).any(|part| part == shown));
    }
}

/// A server and a client with keys of ML-DSA, for one that has them and for one that does not.
#[test]
fn keys_against_quantum_computers() {
    let all = include_str!("../../tests/data/keys.pem");
    let own = all.split_inclusive("-----END PRIVATE KEY-----\n").last();
    let own = own.unwrap().as_bytes();
    let lattice = Rc::new(Identity::read(own, own).unwrap());
    let site = |more: bool| {
        let mut all = vec![(Rc::clone(&lattice), None)];
        all.extend(more.then(|| (curved(), None)));
        let mut site = Site::new(all);
        site.protocols = both().protocols;
        site.ask(Rc::new(
            Callers::new(own, own, None, 1, Keeps::Good).unwrap(),
        ));
        site
    };
    let trust = Authorities::read(own).unwrap();
    for (more, newest, schemes, met) in [
        (false, Version::Tls13, &[][..], Some(0x904)),
        (true, Version::Tls13, &[], Some(0x904)),
        (true, Version::Tls13, &[0x403], Some(0x403)),
        (true, Version::Tls12, &[], Some(0x403)),
        (false, Version::Tls13, &[0x403, 0x905], None),
        (false, Version::Tls12, &[], None),
    ] {
        let peer = peer(site(more));
        let own = Settings {
            newest,
            schemes,
            identity: Some(&lattice),
            trust: match met {
                Some(0x904) => Trust::Only(&trust),
                _ => Trust::Anyone,
            },
            unnamed: true,
            ..settings()
        };
        let client = Client::connect(End(&peer), b"localhost", &own);
        let found = client.as_ref().ok().and_then(|own| own.numbers().0);
        assert_eq!(
            found,
            met,
            "{more} {newest:?} {schemes:x?} {:?}",
            client.err()
        );
        if met == Some(0x904) {
            let peer = peer.borrow();
            let caller = peer.server.agreed.caller.as_ref().unwrap();
            assert_eq!(caller.certificate, lattice.certificate());
        }
    }
}

struct Fixed;
impl Keys for Fixed {
    fn keys(&self) -> Vec<TicketKey> {
        // The second one has gone out of use, but its tickets have not.
        [[1; 48], [2; 48]]
            .iter()
            .filter_map(|own| TicketKey::new(own))
            .collect()
    }
}
#[derive(Default)]
struct Memory(RefCell<Vec<([u8; 32], Vec<u8>)>>);
impl Sessions for Memory {
    fn put(&self, name: &[u8; 32], state: &[u8]) {
        self.0.borrow_mut().push((*name, state.to_vec()));
    }
    fn get(&self, name: &[u8]) -> Option<Vec<u8>> {
        let own = self.0.borrow();
        own.iter()
            .find(|(own, _)| own == name)
            .map(|(_, state)| state.clone())
    }
}
/// What a client hears of tickets.
#[derive(Default)]
struct Heard(std::sync::Mutex<Vec<Session>>);
impl Watch for Heard {
    fn session(&self, session: Session) {
        self.0.lock().unwrap().push(session);
    }
}

#[test]
fn sessions_go_on() {
    let memory: Rc<dyn Sessions> = Rc::new(Memory::default());
    // With TLS 1.2 a client has to ask for tickets.
    for [has_tickets, asks] in [[true, false], [true, true], [false, false]] {
        for newest in [Version::Tls13, Version::Tls12] {
            let site = || Site {
                tickets: has_tickets.then(|| Rc::new(Fixed) as Rc<dyn Keys>),
                sessions: (!asks).then(|| Rc::clone(&memory)),
                ..both()
            };
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let first = peer(site());
            let own = Settings {
                newest,
                tickets: asks,
                watch: Some(&watch),
                ..settings()
            };
            talk(&first, &own).unwrap();
            let session = heard.0.lock().unwrap().pop().expect("a session");
            // As a file has it.
            let session = Session::restored(&session.saved()).unwrap();
            let again = |site: Site| {
                let peer = peer(site);
                talk(
                    &peer,
                    &Settings {
                        session: Some(&session),
                        ..own
                    },
                )
                .unwrap();
                let is_resumed = peer.borrow().server.agreed.is_resumed;
                is_resumed
            };
            assert!(again(site()), "{newest:?} {has_tickets} {asks}");
            // One that is too old, and one of another site.
            assert!(!again(Site {
                life: Duration::ZERO,
                ..site()
            }));
            let other = Site::new(vec![(curved(), None)]);
            assert!(!again(Site {
                protocols: site().protocols,
                tickets: site().tickets,
                sessions: site().sessions,
                ..other
            }));
            // One that is the same but for its owner.
            let mut other = site();
            other.belong(b"another");
            assert!(!again(other));
        }
    }
}

#[derive(Default)]
struct Seen(RefCell<Vec<[u8; 32]>>);
impl Once for Seen {
    fn is_new(&self, name: &[u8; 32]) -> bool {
        let mut own = self.0.borrow_mut();
        let is_new = !own.contains(name);
        own.push(*name);
        is_new
    }
}

/// Early data counts once, and only under the terms that the client knows.
#[test]
fn data_ahead_of_the_handshake() {
    let once: Rc<dyn Once> = Rc::new(Seen::default());
    let site = |terms: Option<&[u8]>, group: u16| Site {
        tickets: Some(Rc::new(Fixed)),
        groups: vec![group],
        early: terms.map(|terms| Early {
            once: Rc::clone(&once),
            terms: terms.to_vec(),
        }),
        ..both()
    };
    let heard = Arc::new(Heard::default());
    let watch: Arc<dyn Watch> = heard.clone();
    let first = peer(site(Some(b"terms"), 29));
    let own = Settings {
        watch: Some(&watch),
        ..settings()
    };
    talk(&first, &own).unwrap();
    let session = heard.0.lock().unwrap().pop().expect("a session");
    assert_eq!(session.early(), MOST);
    let own = Settings {
        session: Some(&session),
        early: Some(b"early"),
        watch: None,
        ..own
    };
    let again = |site: Site| {
        let peer = peer(site);
        let mut client = Client::connect(End(&peer), b"localhost", &own).unwrap();
        client
            .write_all(&b"early question"[client.early()..])
            .unwrap();
        client.flush().unwrap();
        assert!(peer.borrow().server.agreed.is_resumed);
        assert_eq!(peer.borrow().server.plain, b"early question");
        assert!(!peer.borrow().server.is_early());
        peer.borrow_mut().server.send(b"answer", 6).unwrap();
        let mut answer = [0; 6];
        client.read_exact(&mut answer).unwrap();
        let count = client.early();
        drop(client);
        (count, peer.into_inner().came)
    };
    let (count, came) = again(site(Some(b"terms"), 29));
    assert_eq!(count, 5);
    for (terms, group) in [(None, 29), (Some(&b"other"[..]), 29), (Some(b"terms"), 24)] {
        assert_eq!(again(site(terms, group)).0, 0, "{terms:?} {group}");
    }

    // The first of its messages come again, to a server that has them already and to one that
    // does not. The second one answers before the handshake is over.
    let end = |came: &[u8]| 5 + usize::from(came[3]) * 256 + usize::from(came[4]);
    let mut hello = end(&came);
    while came[hello] != 23 {
        hello += end(&came[hello..]);
    }
    let ahead = &came[..hello + end(&came[hello..])];
    for is_new in [false, true] {
        let mut site = site(Some(b"terms"), 29);
        if is_new {
            site.early = Some(Early {
                once: Rc::new(Seen::default()),
                terms: b"terms".to_vec(),
            });
        }
        let mut server = Server::default();
        server.take(ahead, &One(Rc::new(site))).unwrap();
        assert_eq!((server.is_open(), server.is_early()), (is_new, is_new));
        assert_eq!(server.plain, [&b""[..], b"early"][usize::from(is_new)]);
        assert_eq!(server.send(b"answer", 6).is_ok(), is_new);
    }
}

/// What becomes of a client that shows a certificate, and of its session.
#[test]
fn clients_with_certificates() {
    let text = |own: &Identity| bu_cipher::pem::encode("CERTIFICATE", &own.chain[0]);
    let other = |number| {
        let all = include_str!("../../tests/data/keys.pem");
        let own = all
            .split_inclusive("-----END PRIVATE KEY-----\n")
            .nth(number);
        let own = own.unwrap().as_bytes();
        Identity::read(own, own).unwrap()
    };
    let (known, stranger) = (fixture::rsa().unwrap(), other(0));
    let memory: Rc<dyn Sessions> = Rc::new(Memory::default());
    for newest in [Version::Tls13, Version::Tls12] {
        let site = |keeps| {
            let mut site = both();
            site.tickets = Some(Rc::new(Fixed));
            site.sessions = Some(Rc::clone(&memory));
            let callers = Callers::new(text(&known).as_bytes(), b"", None, 1, keeps);
            site.ask(Rc::new(callers.unwrap()));
            site
        };
        // Whether the client got in, and whether it comes back with its session.
        let go = |own: Option<&Identity>, keeps| {
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let own = Settings {
                newest,
                watch: Some(&watch),
                identity: own,
                ..settings()
            };
            let first = peer(site(keeps));
            talk(&first, &own).unwrap();
            let caller = first.borrow().server.agreed.caller.clone();
            let session = heard.0.lock().unwrap().pop();
            let again = session.is_some_and(|session| {
                let next = peer(site(keeps));
                let own = Settings {
                    session: Some(&session),
                    identity: None,
                    ..own
                };
                talk(&next, &own).unwrap();
                let agreed = &next.borrow().server.agreed;
                let known = caller.clone().filter(|_| agreed.is_resumed);
                assert_eq!(agreed.caller, known);
                agreed.is_resumed
            });
            (caller.map(|own| own.verdict), again)
        };
        // Two tickets with the first one do not fit into a record. The second makes the state of a
        // session too long, whatever keeps it.
        let [large, huge] = [15_000, 16_384].map(|size| {
            let mut own = Identity::read(&fixture::identity(), &fixture::key()).unwrap();
            let name = fixture::der(0x82, &[&vec![b'x'; size]]);
            own.chain[0] = fixture::made(&fixture::bytes("300c310a300806035504030c0155"), &[&name]);
            own
        });
        for (own, keeps, found) in [
            (None, Keeps::Good, (None, false)),
            (None, Keeps::Silent, (None, true)),
            (Some(&known), Keeps::Good, (Some(0), true)),
            (Some(&stranger), Keeps::Silent, (Some(18), false)),
            (Some(&stranger), Keeps::Unknown, (Some(18), true)),
            (Some(&large), Keeps::Unknown, (Some(18), true)),
            (Some(&huge), Keeps::Unknown, (Some(18), false)),
        ] {
            assert_eq!(go(own, keeps), found, "{newest:?}");
        }
        // One with the certificate of someone else.
        let mut thief = fixture::rsa().unwrap();
        thief.chain.clone_from(&other(4).chain);
        let peer = peer(site(Keeps::Unknown));
        let own = Settings {
            newest,
            identity: Some(&thief),
            ..settings()
        };
        let _ = Client::connect(End(&peer), b"localhost", &own);
        let peer = peer.borrow();
        assert_eq!(peer.failure, Some(Failure(51, "bad signature")));
        assert_eq!(peer.server.agreed.caller, None);
    }
}

/// However often a client comes back, the look at its certificate gets no younger.
#[test]
fn a_certificate_gets_no_more_time() {
    let memory = Rc::new(Memory::default());
    let known = fixture::rsa().unwrap();
    let text = bu_cipher::pem::encode("CERTIFICATE", &known.chain[0]);
    let since = |state: &[u8]| u64::from_be_bytes(state[6..14].try_into().unwrap());
    for (identity, is_kept) in [(Some(&known), true), (None, false)] {
        let mut session = None;
        for _ in 0..2 {
            let mut site = both();
            site.sessions = Some(memory.clone());
            let callers = Callers::new(text.as_bytes(), b"", None, 1, Keeps::Silent);
            site.ask(Rc::new(callers.unwrap()));
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let own = Settings {
                watch: Some(&watch),
                identity,
                session: session.as_ref(),
                ..settings()
            };
            let peer = peer(site);
            talk(&peer, &own).unwrap();
            assert_eq!(peer.borrow().server.agreed.is_resumed, session.is_some());
            if session.is_none() {
                for (_, state) in memory.0.borrow_mut().iter_mut() {
                    let earlier = since(state) - 100;
                    state[6..14].copy_from_slice(&earlier.to_be_bytes());
                }
            }
            session = heard.0.lock().unwrap().pop();
        }
        let age = now() - since(&memory.0.borrow().last().unwrap().1);
        assert_eq!(age >= 100, is_kept);
    }
}

#[test]
fn refusals() {
    let refused = |site: Site, host: &[u8], settings: &Settings| {
        let peer = peer(site);
        let error = Client::connect(End(&peer), host, settings).err().unwrap();
        let failure = peer.borrow().failure.unwrap();
        assert_eq!(Fault::of(&error), Some(Fault::Alert(failure.0)));
        failure.0
    };
    let own = settings();
    assert_eq!(refused(both(), b"none.test", &own), 112);
    let other = Settings {
        protocols: &[b"imap"],
        ..own
    };
    assert_eq!(refused(both(), b"localhost", &other), 120);
    let modern = Site {
        versions: vec![Version::Tls13],
        ..both()
    };
    let older = Settings {
        newest: Version::Tls12,
        ..own
    };
    assert_eq!(refused(modern, b"localhost", &older), 70);
    let site = Site {
        suites: vec![0x1303],
        ..both()
    };
    let aes = Settings {
        suites: &[0x1301],
        ..own
    };
    assert_eq!(refused(site, b"localhost", &aes), 40);
    // A client that has both versions sees that it was made to take the older one.
    let first = peer(both());
    let _ = Client::connect(End(&first), b"localhost", &own);
    let hello = first.borrow().came.clone();
    let place = hello
        .windows(5)
        .position(|part| part == [3, 4, 3, 3, 0])
        .unwrap();
    let mut hello = hello;
    hello[place + 1] = 5;
    let mut server = Server::default();
    server
        .take(
            &hello[..5 + usize::from(hello[4]) + 256 * usize::from(hello[3])],
            &One(Rc::new(both())),
        )
        .unwrap();
    assert_eq!(server.agreed.version, Some(Version::Tls12));
    assert_eq!(&server.out[11 + 24..][..8], b"DOWNGRD\x01");
}

/// Nothing tells a client which part of a secret was wrong: it hears of the end alone.
#[test]
fn secrets_for_an_rsa_key() {
    let own = rsa();
    let (n, e) = cert::rsa_key(&own.chain).unwrap();
    let seal = |text: &[u8]| dh::power(n, text, e);
    let secret: Vec<u8> = [&[3, 3], &[9; 46][..]].concat();
    let whole = |edit: fn(&mut Vec<u8>)| {
        let mut text = [&[0, 2], &vec![8; n.len() - 51][..], &[0], &secret].concat();
        edit(&mut text);
        own.unsealed(&seal(&text), 0x0303, [5; 48]).to_vec()
    };
    assert_eq!(whole(|_| ()), secret);
    let wrong: [fn(&mut Vec<u8>); 5] = [
        |text| text[1] = 1,
        |text| text[9] = 0,
        |text| *text.iter_mut().rev().nth(48).unwrap() = 1,
        |text| *text.iter_mut().rev().nth(47).unwrap() = 2,
        |text| *text.iter_mut().rev().nth(46).unwrap() = 4,
    ];
    for edit in wrong {
        assert_eq!(whole(edit), [5; 48]);
    }
    assert_eq!(own.unsealed(&n[1..], 0x0303, [5; 48]), [5; 48]);
    assert_eq!(own.unsealed(n, 0x0303, [5; 48]), [5; 48]);
}

/// Whatever comes, the server ends the connection or waits for more.
#[test]
fn damaged_clients() {
    let flights = [Version::Tls13, Version::Tls12].map(|newest| {
        let peer = peer(both());
        let _ = talk(
            &peer,
            &Settings {
                newest,
                ..settings()
            },
        );
        let came = peer.borrow().came.clone();
        came
    });
    let sites = One(Rc::new(both()));
    // What a client answers when it is asked for a certificate, as TLS 1.2 has it: without keys.
    let shown = rsa();
    let list = sized(3, &sized(3, &shown.chain[0]));
    let shown = [message(11, &list), message(11, &sized(3, &[]))];
    bu_damage::run("certificates of clients", 800, 1 << 18, &shown, |bytes| {
        let mut server = Server::default();
        if server
            .shown(bytes.get(4..).unwrap_or_default(), false)
            .is_ok()
        {
            let _ = server.proven(&both(), bytes, b"");
        }
    });
    bu_damage::run("TLS clients", 400, 1 << 18, &flights, |bytes| {
        let mut server = Server::default();
        let _ = server.take(bytes, &sites);
        assert!(server.out.len() < 1 << 17 && server.plain.is_empty());
    });
    // The parser of the first message alone.
    let hellos = flights.map(|flight| {
        flight[9..5 + usize::from(flight[4]) + 256 * usize::from(flight[3])].to_vec()
    });
    bu_damage::run("TLS first messages", 20_000, 1 << 18, &hellos, |bytes| {
        let _ = Asked::read(bytes);
    });
}
