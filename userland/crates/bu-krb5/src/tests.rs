//! A client against the realms and the servers of `fixture`.
use crate::{
    cache,
    conf::Conf,
    crypt::Kind,
    fixture::{accept, host, Realm},
    message::code,
    realm::now,
    spnego, Ask, Client, Error, Give, Name, Principal,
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
fn ask(names: &[Name]) -> Ask<'_> {
    Ask {
        service: "HTTP",
        names,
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
            let (mut own, token) = client.begin(&ask(&[Name::given(host)])).unwrap();
            let (guest, answer) = accept(&spnego::offer(&token), b"").unwrap();
            assert_eq!(guest.client, "alice@A.EXAMPLE", "{kind:?}");
            assert_eq!(guest.server, format!("{name}@A.EXAMPLE"));
            assert!(!guest.gave && guest.bound && own.is_exact());
            spnego::finish(&mut own, &answer).unwrap();
            // One from the network gets the same ticket, but does not count as the server that was meant.
            let found = [Name::found("x.a.example"), Name::found(host)];
            assert!(!client.begin(&ask(&found)).unwrap().0.is_exact());
        }
    });
}
#[test]
fn a_false_server_proves_nothing() {
    realms("", |mut client| {
        let (mut own, token) = client.begin(&ask(&[Name::given("one.a.example")])).unwrap();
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
        let (mut other, _) = client.begin(&ask(&[Name::given("one.a.example")])).unwrap();
        assert!(spnego::finish(&mut other, &answer).is_err());
        spnego::finish(&mut own, &answer).unwrap();
        // With a signature.
        let (mut own, token) = client.begin(&ask(&[Name::given("one.a.example")])).unwrap();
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
            let names = [Name::given(host)];
            let asked = Ask {
                mutual,
                ..ask(&names)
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
                    ..ask(&[Name::given("one.a.example")])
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
            let name = client.whole(&Name::given("One.B.example."));
            let (_, token) = client.begin(&ask(&[name])).unwrap();
            let (guest, _) = accept(&token, b"").unwrap();
            assert_eq!(guest.server, "HTTP/one.b.example@B.EXAMPLE");
            assert_eq!(guest.client, "alice@A.EXAMPLE");
        });
    }
    realms("", |mut client| {
        let mut said = |host: &str| {
            let begun = client.begin(&ask(&[Name::given(host)]));
            begun.err().unwrap().to_string()
        };
        let missing = "Server HTTP/x.a.example@A.EXAMPLE not found in Kerberos database";
        assert_eq!(said("x.a.example"), missing);
        let missing = "Server HTTP/x.b.example@B.EXAMPLE not found in Kerberos database";
        assert_eq!(said("x.b.example"), missing);
    });
    realms("[domain_realm]\n.c.example = B.EXAMPLE", |mut client| {
        let error = client.begin(&ask(&[Name::given("x.c.example")])).err().unwrap();
        assert!(error.to_string().contains("circle"), "{error}");
        // The ticket for its own realm that the other one gave does not count later.
        client.begin(&ask(&[Name::given("one.a.example")])).unwrap();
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

#[test]
fn a_server_with_keys() {
    realms("", |mut client| {
        for (name, kind) in HOSTS {
            let server = host("A.EXAMPLE", &[(name, kind)]);
            let names = [Name::given(name.strip_prefix("HTTP/").unwrap())];
            let asked = Ask {
                give: Give::Always,
                ..ask(&names)
            };
            let (mut own, token) = client.begin(&asked).unwrap();
            let (mut guest, answer) = server.accept(&token, None).ok().unwrap();
            assert_eq!(guest.client.to_string(), "alice@A.EXAMPLE");
            let gift = guest.gift.unwrap();
            assert_eq!(gift.server.to_string(), "krbtgt/A.EXAMPLE@A.EXAMPLE");
            // What a server keeps of it reads back.
            let kept = cache::read(&cache::write(&gift.client, &[gift.clone()])).unwrap();
            assert_eq!(kept.tickets[0].bytes, gift.bytes);
            own.finish(&answer).unwrap();
            // Signatures of both sides, each for one time and one text.
            for text in [&b"one"[..], b"", &[7; 300]] {
                let (said, heard) = (own.vouch(text), guest.context.vouch(text));
                assert!(!own.vouched(text, &said) && !guest.context.vouched(text, &heard));
                for at in 0..said.len() {
                    let mut changed = said.clone();
                    changed[at] ^= 1;
                    assert!(!guest.context.vouched(text, &changed), "{kind:?} {at}");
                    assert!(!guest.context.vouched(text, &said[..at]));
                }
                assert!(!guest.context.vouched(b"another", &said));
                assert!(guest.context.vouched(text, &said) && own.vouched(text, &heard));
                assert!(!guest.context.vouched(text, &said) && !own.vouched(text, &heard));
            }
            // Its clock, and those of the realm and of the client.
            let time = now().0;
            let code = |now: i64| server.check(&token, None, now).err();
            assert_eq!(code(time + 290), None);
            assert_eq!(code(time + 310), Some(code::SKEW));
            assert_eq!(code(time - 310), Some(code::SKEW));
            assert_eq!(code(4_000_000_301), Some(code::LATE));
            assert_eq!(code(-301), Some(code::EARLY));
            // The key of another service, and one that is not the right one.
            let other = host("A.EXAMPLE", &[("HTTP/five.a.example", kind)]);
            assert_eq!(other.check(&token, None, time).err(), Some(code::NOT_US));
            let mut denied = other.accept(&token, None).err().unwrap();
            assert_eq!(denied.to_string(), "The ticket isn't for us");
            let error = own.finish(&denied.token).err().unwrap();
            assert_eq!(error.to_string(), denied.to_string());
            denied.token.truncate(9);
            assert!(own.finish(&denied.token).is_err());
        }
    });
}
#[test]
fn damaged_tokens() {
    realms("", |mut client| {
        let server = host("A.EXAMPLE", &HOSTS);
        let time = now().0;
        let mut good = Vec::new();
        for give in [Give::Never, Give::Always] {
            let names = [Name::given("one.a.example")];
            let asked = Ask {
                give,
                ..ask(&names)
            };
            good.push(client.begin(&asked).unwrap().1);
        }
        bu_damage::run("tokens", 60_000, 1 << 18, &good, |token| {
            // The marks around the encrypted parts are not signed, so some changes do nothing.
            if let Ok((guest, _)) = server.check(token, None, time) {
                assert_eq!(guest.client.to_string(), "alice@A.EXAMPLE");
                assert_eq!(guest.server.to_string(), "HTTP/one.a.example@A.EXAMPLE");
            }
        });
        let (mut own, token) = client.begin(&ask(&[Name::given("one.a.example")])).unwrap();
        let (_, answer) = server.accept(&token, None).ok().unwrap();
        let denied = host("A.EXAMPLE", &[]).accept(&token, None).err().unwrap();
        bu_damage::run(
            "proofs",
            20_000,
            1 << 16,
            &[answer, denied.token],
            |bytes| {
                let _ = own.finish(bytes);
            },
        );
    });
}

#[test]
fn users_of_this_machine() {
    let person = |name: &str| {
        let (name, realm) = name.split_once('@').unwrap_or((name, "A.EXAMPLE"));
        let names: Vec<&[u8]> = name.split('/').map(str::as_bytes).collect();
        Principal::new(1, realm.as_bytes(), &names)
    };
    let user = |more: &str, name: &str| {
        let text = format!(
            "[libdefaults]\ndefault_realm = A.EXAMPLE\n[realms]\nA.EXAMPLE = {{\n{more}\n}}"
        );
        Conf::read(&text).unwrap().user(&person(name))
    };
    assert_eq!(user("", "ben").as_deref(), Some("ben"));
    assert_eq!(user("", "ben/admin"), None);
    assert_eq!(user("", "ben@B.EXAMPLE"), None);
    // What Debian's libkrb5 makes of these rules was seen with its sshd.
    for (rule, name, want) in [
        ("[2:$1](ben)", "ben/admin", Some("ben")),
        ("[2:$1](ben)", "ben", None),
        ("[2:$1;$2](.*;admin$)s/;admin$//", "ben/admin", Some("ben")),
        (
            "[1:$1@$0](ben@B.EXAMPLE)s/@.*//",
            "ben@B.EXAMPLE",
            Some("ben"),
        ),
        ("[1:$1](ben)s/b/u/ s/e/n/s/n$/a/", "ben", Some("una")),
        ("[1:$1$1](benben)s/ben/una/", "ben", Some("unaben")),
        ("[1:$1$1](benben)s/ben/una/g", "ben", Some("unauna")),
        ("[1:$1](b.*)s/en/&\\1/", "ben", Some("b&\\1")),
        ("[1:$1](b)", "ben", None),
        ("[1:$1](be|ben)", "ben", Some("ben")),
        ("(ben)s/ben/una/", "ben", Some("una")),
        ("[1:$1]", "ben", Some("ben")),
        ("[1:$1](.*)s/.*/una/g", "ben", Some("una")),
        ("[1:$1](.*)s/x*/-/g", "ben", Some("-b-e-n-")),
        ("[1:$2](.*)", "ben", None),
        ("[1](ben)", "ben", None),
        ("[1:$1](ben)s/ben/una", "ben", None),
        ("[1:$1](ben)s/BEN/una/i", "ben", None),
        ("[1:$1](.*)s/.*//", "ben", None),
        ("una", "ben", None),
    ] {
        let rule = format!("auth_to_local = RULE:{rule}");
        assert_eq!(user(&rule, name).as_deref(), want, "{rule}");
    }
    let both = "auth_to_local = RULE:[2:$1](x)\nauth_to_local = DEFAULT";
    assert_eq!(user(both, "ben").as_deref(), Some("ben"));
    let named = "auth_to_local_names = {\nben/admin = root\nben = una\n}";
    assert_eq!(user(named, "ben/admin").as_deref(), Some("root"));
    assert_eq!(user(named, "ben").as_deref(), Some("una"));
    assert_eq!(user(named, "eve").as_deref(), Some("eve"));
    assert_eq!(user(named, "ben@B.EXAMPLE"), None);
    // A name with the marks of others in it, and with bytes that do not show.
    let odd = Principal::new(1, b"B.EXAMPLE", &[b"ben@A.EXAMPLE\n\xff\x1b\xc2\x85"]);
    let shown = "ben\\@A.EXAMPLE\\n\\xff\\x1b\\xc2\\x85@B.EXAMPLE";
    assert_eq!(odd.to_string(), shown);
    assert_eq!(Principal::parse(shown.as_bytes()), None);
    // None of these is a user, whatever the rule makes of it.
    let any = "auth_to_local = RULE:[1:ben]\nauth_to_local = DEFAULT\n\
               auth_to_local_names = {\nben\u{fffd} = ben\nben\\n = ben\n}";
    let conf = format!("[libdefaults]\ndefault_realm = A.EXAMPLE\n[realms]\nA.EXAMPLE = {{\n{any}\n}}");
    let conf = Conf::read(&conf).unwrap();
    for name in [&b"ben\xff"[..], b"ben\0", b"ben\n", b"ben\x1b", "ben\u{fffd}".as_bytes(), b"ben@x", b"ben/x"] {
        let who = Principal::new(1, b"A.EXAMPLE", &[name]);
        let by_rule = conf.user(&who).filter(|user| user == "ben");
        assert_eq!(by_rule, None, "{who}");
    }
    assert_eq!(conf.user(&Principal::new(1, b"A.EXAMPLE\xff", &[b"eve"])), None);
    assert_eq!(conf.user(&person("eve")).as_deref(), Some("ben"));
}
#[test]
fn names_in_files() {
    let parse = |text: &str| {
        let (names, realm) = Principal::parse(text.as_bytes())?;
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        Some((names.into_iter().map(text).collect::<Vec<_>>(), realm.map(text)))
    };
    for (text, names, realm) in [
        ("ben", &["ben"][..], None),
        ("host/one.a@A", &["host", "one.a"], Some("A")),
        ("a\\/b\\@c\\\\\\n\\t\\b\\0@A\\@B", &["a/b@c\\\n\t\u{8}\0"], Some("A@B")),
    ] {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        assert_eq!(parse(text), Some((names, realm.map(str::to_owned))), "{text}");
    }
    for text in ["", "@A", "ben@", "ben/@A", "ben@A@B", "ben@A/B", "ben\\", "ben@A\\", "b\\x65n", "ben\0@A"] {
        assert_eq!(parse(text), None, "{text:?}");
    }
}
/// A server checks that the realm which said yes to a password knows this machine.
#[test]
fn a_realm_vouches_for_one_name_of_the_host() {
    const KIND: Kind = Kind::Aes256Sha1;
    let known = [("host/one.a.example", KIND), ("HTTP/one.a.example", KIND)];
    let realm = realm("A.EXAMPLE", &known, &[]);
    let cache = cache::read(&realm.cache("alice")).unwrap();
    let realm = Served::new(realm);
    let conf = format!("[realms]\nA.EXAMPLE = {{\nkdc = 127.0.0.1:{}\n}}\n", realm.port);
    let vouches = |home: &str, names: &[&str]| {
        let names: Vec<_> = names.iter().map(|name| (*name, KIND)).collect();
        let mut client = Client::of(Conf::read(&conf).unwrap(), vec![cache.clone()]);
        let until = std::time::Instant::now() + Duration::from_secs(20);
        host(home, &names).vouches(&mut client, until).map_err(|why| why.to_string())
    };
    let good = ["host", "HTTP/one.a.example", "host/gone.a.example", "host/one.a.example"];
    assert_eq!(vouches("A.EXAMPLE", &good), Ok(()));
    let missing = "Server host/gone.a.example@A.EXAMPLE not found in Kerberos database";
    assert_eq!(vouches("A.EXAMPLE", &good[..3]), Err(missing.into()));
    // Whoever has the key of a web server proves nothing with it.
    let none = "the keytab has no key for host/NAME";
    assert_eq!(vouches("A.EXAMPLE", &good[..2]), Err(none.into()));
    assert!(vouches("OLD.EXAMPLE", &good).is_err());
}
#[test]
fn the_list_of_a_user() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let home = std::env::temp_dir().join(format!("k5login-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let (uid, _) = bu_sys::user_ids();
    let list = home.join(".k5login");
    let ben = Principal::new(1, b"A.EXAMPLE", &[b"ben"]);
    let eve = Principal::new(1, b"B.EXAMPLE", &[b"eve"]);
    let lets = |more: &str, who: &Principal| {
        let text = format!("[libdefaults]\ndefault_realm = A.EXAMPLE\n{more}");
        let conf = Conf::read(&text).unwrap();
        conf.lets(who, "ben", uid, &home)
    };
    assert!(lets("", &ben) && !lets("", &eve));
    let put = |text: &[u8], mode: u32| {
        fs::write(&list, text).unwrap();
        fs::set_permissions(&list, fs::Permissions::from_mode(mode)).unwrap();
    };
    put(b"x@Y\neve@B.EXAMPLE", 0o644);
    assert!(!lets("", &ben) && lets("", &eve));
    assert!(lets("k5login_authoritative = false", &ben));
    for (text, mode) in [
        ("eve@B.EXAMPLE \n", 0o644),
        ("eve\n", 0o644),
        ("eve@B.EXAMPLE@B.EXAMPLE\neve@B.EXAMPLE\\\neve@\n\\eve@B.EXAMPLE\n", 0o644),
        ("", 0o644),
        ("eve@B.EXAMPLE\n", 0o664),
        ("eve@B.EXAMPLE\n", 0o646),
    ] {
        put(text.as_bytes(), mode);
        assert!(!lets("", &ben) && !lets("", &eve), "{text:?} {mode:o}");
    }
    // A name with a byte that is no text, and what a page would show for it.
    let odd = Principal::new(1, b"B.EXAMPLE", &[b"eve\xff"]);
    let other = Principal::new(1, b"B.EXAMPLE", &["eve\u{fffd}".as_bytes()]);
    for (line, is_odd, is_other) in [
        (&b"eve\xff@B.EXAMPLE"[..], true, false),
        ("eve\u{fffd}@B.EXAMPLE".as_bytes(), false, true),
        (b"eve\\xff@B.EXAMPLE", false, false),
    ] {
        put(line, 0o644);
        assert_eq!((lets("", &odd), lets("", &other)), (is_odd, is_other), "{line:?}");
    }
    fs::rename(&list, home.join("ben")).unwrap();
    fs::set_permissions(home.join("ben"), fs::Permissions::from_mode(0o600)).unwrap();
    put(b"eve@B.EXAMPLE\n", 0o600);
    fs::write(home.join("ben"), "ben@A.EXAMPLE\n").unwrap();
    let folder = format!("k5login_directory = {}", home.display());
    assert!(lets(&folder, &ben) && !lets(&folder, &eve));
    fs::remove_dir_all(&home).unwrap();
}
