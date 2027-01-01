//! TLS 1.1 and 1.0, for a site that names them and for all others.
use super::*;

const OLD: [Version; 2] = [Version::Tls10, Version::Tls11];
fn all() -> Vec<Version> {
    vec![
        Version::Tls10,
        Version::Tls11,
        Version::Tls12,
        Version::Tls13,
    ]
}
fn site() -> Site {
    Site {
        versions: all(),
        ..both()
    }
}
fn asks<'a>(oldest: Version, newest: Version) -> Settings<'a> {
    Settings {
        oldest,
        newest,
        ..settings()
    }
}

#[test]
fn each_old_suite() {
    let fits = |suite: &&Suite| {
        !matches!(suite.by, By::Password | By::PasswordRsa) && suite.under(Version::Tls10).is_some()
    };
    let mut count = 0;
    for suite in OLDER.iter().filter(fits) {
        for version in OLD {
            let peer = peer(Site {
                suites: vec![suite.id],
                ..site()
            });
            let suites = [suite.id];
            let own = Settings {
                suites: &suites,
                ..asks(version, version)
            };
            if let Err(error) = talk(&peer, &own) {
                panic!("{:?} {version:?}: {error}", names::suite(suite.id));
            }
            let peer = peer.borrow();
            assert_eq!(peer.failure, None);
            assert_eq!(peer.server.agreed.version, Some(version));
            // Every record has the version that was agreed on.
            assert_eq!(peer.sent[1..3], [3, version.minor()]);
            count += 1;
        }
    }
    assert!(count >= 14, "{count}");
}

/// Nobody gets below TLS 1.2 where the site does not say so, whatever the client asks for.
#[test]
fn no_site_goes_below_by_itself() {
    for version in OLD {
        let newer = all().into_iter().filter(|own| *own > version).collect();
        for versions in [
            both().versions,
            vec![Version::Tls12],
            vec![Version::Tls13],
            newer,
        ] {
            let peer = peer(Site { versions, ..both() });
            let met = Client::connect(End(&peer), b"localhost", &asks(version, version));
            assert!(met.is_err(), "{version:?}");
            assert_eq!(peer.borrow().failure.unwrap().0, 70);
        }
    }
}

/// The newest version that both have goes on, and a client that has better ones sees that.
#[test]
fn the_newest_of_both() {
    for (versions, newest, want) in [
        (all(), Version::Tls13, Version::Tls13),
        (all(), Version::Tls12, Version::Tls12),
        (all(), Version::Tls11, Version::Tls11),
        (OLD.to_vec(), Version::Tls12, Version::Tls11),
        (vec![Version::Tls10], Version::Tls12, Version::Tls10),
        (
            vec![Version::Tls10, Version::Tls12],
            Version::Tls11,
            Version::Tls10,
        ),
    ] {
        let peer = peer(Site {
            versions: versions.clone(),
            ..both()
        });
        talk(&peer, &asks(Version::Tls10, newest)).unwrap();
        let peer = peer.borrow();
        assert_eq!(
            peer.server.agreed.version,
            Some(want),
            "{versions:?} {newest:?}"
        );
        // ServerHello has the random value behind its version.
        let end = &peer.sent[11 + 24..][..8];
        let better = *versions.iter().max().unwrap();
        let mark = match (want, better) {
            (Version::Tls12, Version::Tls13) => Some(1),
            (Version::Tls10 | Version::Tls11, Version::Tls12 | Version::Tls13) => Some(0),
            _ => None,
        };
        assert_eq!(end.starts_with(b"DOWNGRD"), mark.is_some());
        assert!(mark.is_none_or(|mark| end[7] == mark));
    }
}

#[test]
fn old_sessions_go_on() {
    for version in OLD {
        for has_tickets in [false, true] {
            let memory: Rc<dyn Sessions> = Rc::new(Memory::default());
            let site = |versions: Vec<Version>| Site {
                versions,
                tickets: has_tickets.then(|| Rc::new(Fixed) as Rc<dyn Keys>),
                sessions: (!has_tickets).then(|| Rc::clone(&memory)),
                ..both()
            };
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let own = Settings {
                tickets: has_tickets,
                watch: Some(&watch),
                ..asks(version, version)
            };
            talk(&peer(site(all())), &own).unwrap();
            let session = heard.0.lock().unwrap().pop().expect("a session");
            let own = Settings {
                session: Some(&session),
                ..own
            };
            let again = peer(site(all()));
            talk(&again, &own).unwrap();
            assert!(again.borrow().server.agreed.is_resumed);
            // No session brings back a version that the site has given up.
            let gone = peer(site(vec![Version::Tls12, Version::Tls13]));
            assert!(Client::connect(End(&gone), b"localhost", &own).is_err());
        }
    }
}

#[test]
fn old_clients_with_certificates() {
    for version in OLD {
        for own in [rsa(), curved()] {
            let mut site = site();
            let callers = Callers::new(&fixture::identity(), b"", None, 1, Keeps::Good);
            site.ask(Rc::new(callers.unwrap()));
            let peer = peer(site);
            let settings = Settings {
                identity: Some(&own),
                ..asks(version, version)
            };
            talk(&peer, &settings).unwrap();
            let peer = peer.borrow();
            let caller = peer.server.agreed.caller.as_ref().unwrap();
            assert_eq!(caller.certificate, own.certificate());
        }
    }
}

#[test]
fn damaged_old_clients() {
    let flights = OLD.map(|version| {
        let peer = peer(site());
        let _ = talk(&peer, &asks(version, version));
        let came = peer.borrow().came.clone();
        came
    });
    let sites = One(Rc::new(site()));
    // The curve makes a table that stays when it has had some use. That is no memory for a client.
    for _ in 0..20 {
        bu_cipher::ec::Name::P256.secret(&[1; 80]).public();
    }
    bu_damage::run("old TLS clients", 400, 1 << 18, &flights, |bytes| {
        let mut server = Server::default();
        let _ = server.take(bytes, &sites);
        assert!(server.out.len() < 1 << 17 && server.plain.is_empty());
    });
    let shown = [
        [&sized(2, &[1; 256])[..]].concat(),
        [&sized(2, &[1; 70])[..]].concat(),
    ];
    let chains = [rsa(), curved()].map(|own| own.chain.clone());
    bu_damage::run("old proofs of clients", 400, 1 << 12, &shown, |bytes| {
        for chain in &chains {
            assert!(super::super::old::proven(chain, bytes, b"text").is_err());
        }
    });
}
