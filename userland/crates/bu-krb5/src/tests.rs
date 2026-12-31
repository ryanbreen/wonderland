//! A client against the realms and the servers of `fixture`.
use crate::{
    cache,
    conf::Conf,
    crypt::Kind,
    fixture::{accept, Realm},
    spnego, Ask, Client, Error, Give,
};
use std::{
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

/// A realm that answers on a socket until it is dropped.
struct Served {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Served {
    fn new(realm: Realm) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        socket
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            let mut bytes = [0; 1 << 16];
            while !stopped.load(Ordering::Relaxed) {
                if let Ok((size, from)) = socket.recv_from(&mut bytes) {
                    socket.send_to(&realm.answer(&bytes[..size]), from).unwrap();
                }
            }
        });
        Self {
            port,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for Served {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().map(thread::JoinHandle::join);
    }
}
fn realm(name: &str, services: &[(&str, Kind)], others: &[(&str, &str)]) -> Realm {
    let services = services.iter().map(|(name, kind)| ((*name).into(), *kind));
    let others = others
        .iter()
        .map(|(name, end)| ((*name).into(), (*end).into()));
    Realm {
        name: name.into(),
        services: services.collect(),
        others: others.collect(),
    }
}
const HOSTS: [(&str, Kind); 4] = [
    ("HTTP/one.a.example", Kind::Aes128Sha1),
    ("HTTP/two.a.example", Kind::Aes256Sha1),
    ("HTTP/three.a.example", Kind::Aes128Sha2),
    ("HTTP/four.a.example", Kind::Aes256Sha2),
];
/// The realm A, which refers to B, and B, which knows one server.
fn realms(more: &str, test: impl FnOnce(Client)) {
    let first = realm("A.EXAMPLE", &HOSTS, &[("B.EXAMPLE", ".b.example")]);
    let cache = cache::read(&first.cache("alice")).unwrap();
    let first = Served::new(first);
    let back = [("A.EXAMPLE", ".c.example")];
    let second = Served::new(realm(
        "B.EXAMPLE",
        &[("HTTP/one.b.example", Kind::Aes256Sha1)],
        &back,
    ));
    let conf = format!(
        "[libdefaults]\ndns_canonicalize_hostname = no\nqualify_shortname = \"\"\n{more}\n[realms]\n\
         A.EXAMPLE = {{\nkdc = 127.0.0.1:{}\n}}\nB.EXAMPLE = {{\nkdc = 127.0.0.1:{}\n}}\n",
        first.port, second.port
    );
    test(Client::of(Conf::read(&conf).unwrap(), vec![cache]));
}
fn ask(host: &str) -> Ask<'_> {
    Ask {
        service: "HTTP",
        host,
        give: Give::Never,
        binding: b"",
        mutual: true,
        until: None,
    }
}

#[test]
fn a_ticket_opens_a_context() {
    realms("", |mut client| {
        for (name, kind) in HOSTS {
            let host = name.strip_prefix("HTTP/").unwrap();
            let (mut own, token) = client.begin(&ask(host)).unwrap();
            let (guest, answer) = accept(&spnego::offer(&token), b"").unwrap();
            assert_eq!(guest.client, "alice@A.EXAMPLE", "{kind:?}");
            assert_eq!(guest.server, format!("{name}@A.EXAMPLE"));
            assert!(!guest.gave && guest.bound);
            spnego::finish(&mut own, &answer).unwrap();
        }
    });
}
#[test]
fn a_false_server_proves_nothing() {
    realms("", |mut client| {
        let (mut own, token) = client.begin(&ask("one.a.example")).unwrap();
        let (_, answer) = accept(&spnego::offer(&token), b"").unwrap();
        for at in 0..answer.len() {
            let mut changed = answer.clone();
            changed[at] ^= 1;
            // The state and the mechanism are only words.
            let words = answer.len() - own_size(&answer);
            assert!(
                spnego::finish(&mut own, &changed).is_err() || at < words,
                "{at}"
            );
        }
        // The answer to another token.
        let (mut other, _) = client.begin(&ask("one.a.example")).unwrap();
        assert!(spnego::finish(&mut other, &answer).is_err());
        spnego::finish(&mut own, &answer).unwrap();
        // With a signature.
        let (mut own, token) = client.begin(&ask("one.a.example")).unwrap();
        let (guest, _) = accept(&spnego::offer(&token), b"").unwrap();
        let mut signed = spnego::answer(&guest.context, true).unwrap();
        spnego::finish(&mut own, &signed).unwrap();
        *signed.last_mut().unwrap() ^= 1;
        assert!(spnego::finish(&mut own, &signed).is_err());
    });
}
#[test]
fn texts_in_tokens() {
    realms("", |mut client| {
        for (at, (name, kind)) in HOSTS.into_iter().enumerate() {
            let host = name.strip_prefix("HTTP/").unwrap();
            let mutual = at % 2 == 0;
            let asked = Ask {
                mutual,
                ..ask(host)
            };
            let (mut own, token) = client.begin(&asked).unwrap();
            let (mut guest, answer) = accept(&token, b"").unwrap();
            assert_eq!(answer.is_empty(), !mutual);
            if mutual {
                own.finish(&answer).unwrap();
            }
            for (text, hide) in [(&b"one"[..], false), (b"", true), (&[7; 5000], true)] {
                let token = guest.context.wrap(text, hide).unwrap();
                assert_eq!(token.windows(3).any(|w| w == b"one"), !hide);
                for byte in 0..token.len().min(90) {
                    let mut changed = token.clone();
                    changed[byte] ^= 2;
                    assert!(own.unwrap(&changed).is_err(), "{kind:?} {byte}");
                    assert!(own.unwrap(&token[..byte]).is_err());
                }
                // Turned to the right by 3 bytes, as some senders do.
                let mut turned = token.clone();
                turned[7] = 3;
                turned[16..].rotate_right(3);
                assert_eq!(own.unwrap(&turned).unwrap(), (text.to_vec(), hide));
                // Not again.
                assert!(own.unwrap(&token).is_err());
                // What this side said comes back.
                let said = own.wrap(text, hide).unwrap();
                assert!(own.unwrap(&said).is_err());
                assert_eq!(guest.context.unwrap(&said).unwrap(), (text.to_vec(), hide));
            }
        }
    });
}

/// The size of the token of Kerberos in an answer.
fn own_size(answer: &[u8]) -> usize {
    let start = answer.iter().position(|b| *b == 0x60).unwrap();
    answer.len() - start
}

#[test]
fn a_ticket_handed_on_and_a_channel() {
    realms("", |mut client| {
        let given = |client: &mut Client, give, binding: &[u8]| {
            let (_, token) = client
                .begin(&Ask {
                    give,
                    binding,
                    ..ask("one.a.example")
                })
                .unwrap();
            let (guest, _) = accept(&token, b"channel").unwrap();
            (guest.gave, guest.bound)
        };
        assert_eq!(given(&mut client, Give::Always, b"channel"), (true, true));
        assert_eq!(given(&mut client, Give::Policy, b""), (true, false));
        assert_eq!(given(&mut client, Give::Never, b"other"), (false, false));
    });
}

#[test]
fn realms_refer_to_others() {
    let named = "[domain_realm]\n.b.example = B.EXAMPLE";
    for more in ["", named] {
        realms(more, |mut client| {
            let (_, token) = client.begin(&ask("One.B.example.")).unwrap();
            let (guest, _) = accept(&token, b"").unwrap();
            assert_eq!(guest.server, "HTTP/one.b.example@B.EXAMPLE");
            assert_eq!(guest.client, "alice@A.EXAMPLE");
        });
    }
    realms("", |mut client| {
        let mut said = |host: &str| client.begin(&ask(host)).err().unwrap().to_string();
        let missing = "Server HTTP/x.a.example@A.EXAMPLE not found in Kerberos database";
        assert_eq!(said("x.a.example"), missing);
        let missing = "Server HTTP/x.b.example@B.EXAMPLE not found in Kerberos database";
        assert_eq!(said("x.b.example"), missing);
    });
    realms("[domain_realm]\n.c.example = B.EXAMPLE", |mut client| {
        let error = client.begin(&ask("x.c.example")).err().unwrap();
        assert!(error.to_string().contains("circle"), "{error}");
        // The ticket for its own realm that the other one gave does not count later.
        client.begin(&ask("one.a.example")).unwrap();
    });
}

#[test]
fn caches() {
    let realm = realm("A.EXAMPLE", &[], &[]);
    let bytes = realm.cache("alice");
    let cache = cache::read(&bytes).unwrap();
    assert_eq!(cache.owner.to_string(), "alice@A.EXAMPLE");
    assert_eq!(
        cache.tickets[0].server.to_string(),
        "krbtgt/A.EXAMPLE@A.EXAMPLE"
    );
    // Version 3 has no head, and the kind of a key twice.
    let kind = bytes
        .windows(6)
        .position(|w| w == [0, 18, 0, 0, 0, 32])
        .unwrap();
    let old = [&[5, 3], &bytes[4..kind + 2], &[0, 18], &bytes[kind + 2..]].concat();
    assert_eq!(
        cache::read(&old).unwrap().tickets[0].bytes,
        cache.tickets[0].bytes
    );
    // The clock of the realm.
    let ahead = [
        &[5, 4, 0, 12, 0, 1, 0, 8, 255, 255, 255, 196, 0, 0, 0, 0],
        &bytes[4..],
    ]
    .concat();
    assert_eq!(cache::read(&ahead).unwrap().ahead, -60);
    for size in 0..bytes.len() {
        assert!(cache::read(&bytes[..size]).is_none_or(|cache| cache.tickets.is_empty()));
    }
    let conf = Conf::read("[libdefaults]\nkcm_socket = /nonexistent/x").unwrap();
    let find = |name: &str| cache::find(name.as_bytes(), &conf);
    assert!(matches!(find("API:x"), Err(Error::Refused(_))));
    assert!(matches!(find("KCM:"), Err(Error::Failed(_))));
    for name in [
        "FILE:/nonexistent/x",
        "DIR:/nonexistent",
        "DIR::/nonexistent/tkt",
        "ODD:x",
        "KEYRING:odd:x",
    ] {
        assert!(matches!(find(name), Err(Error::Without)), "{name}");
    }
}
