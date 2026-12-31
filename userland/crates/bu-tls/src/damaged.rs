//! What a server sends, damaged, to each parser of it.
use super::client::request;
use super::exchange::{P256, X25519};
use super::fixture::{self, Site, Staple};
use super::hello;
use super::hello::{retry_request, server_hello, Reply};
use super::premaster::Theirs;
use super::quic::{Level, Side};
use super::session::Session;
use super::wait::now;
use super::*;
use bu_damage::run;
use std::net::{Ipv4Addr, TcpListener, TcpStream};

/// What comes from a server, whatever the client says.
struct Script<'a>(&'a [u8]);
impl Read for Script<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Write for Script<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// A stream that keeps what came.
struct Kept(TcpStream, Vec<u8>);
impl Read for Kept {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = self.0.read(out)?;
        self.1.extend(&out[..count]);
        Ok(count)
    }
}
impl Write for Kept {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn settings(newest: Version) -> Settings<'static> {
    Settings {
        trust: Trust::Anyone,
        protocols: &[b"h2", b"http/1.1"],
        newest,
        oldest: newest.min(Version::Tls12),
        groups: &[X25519, P256],
        status: true,
        login: Some(fixture::LOGIN),
        ..Settings::default()
    }
}
/// The bytes that such a server sends for a handshake.
fn flight(newest: Version, suite: u16, identity: Option<&Identity>) -> Vec<u8> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let site = Site {
                newest,
                suite: Some(suite),
                protocols: &[b"http/1.1"],
                asks: true,
                identity,
                staple: Some(Staple::Good),
                ..Site::default()
            };
            fixture::accept(listener.accept().unwrap().0, &site)
                .unwrap()
                .close()
                .unwrap();
        });
        let stream = Kept(socket, Vec::new());
        let mut own = Client::connect(stream, b"localhost", &settings(newest)).unwrap();
        own.read_to_end(&mut Vec::new()).unwrap();
        std::mem::take(&mut own.get_mut().1)
    })
}
/// The handshake messages in records that nothing protects.
fn messages(mut flight: &[u8]) -> Vec<Vec<u8>> {
    let mut whole = Vec::new();
    while let Ok(([22, ..], body)) = now(record::frame(&mut flight, |_| ())) {
        whole.extend(body);
    }
    let mut out = Vec::new();
    while let Some(size) = complete(&whole).unwrap() {
        out.push(whole.drain(..size).collect());
    }
    out
}

#[test]
fn damaged_handshakes() {
    let rsa = cert::tests::rsa_identity();
    let good = [
        flight(Version::Tls13, 0x1301, None),
        flight(Version::Tls12, 0xc02b, None),
        flight(Version::Tls12, 0x003c, Some(&rsa)),
        flight(Version::Tls12, 0xc01d, None),
        flight(Version::Tls10, 0xc009, None),
        flight(Version::Tls10, 0x0033, Some(&rsa)),
    ];
    let newest = [Version::Tls13, Version::Tls12, Version::Tls10];
    for (at, newest) in newest.into_iter().enumerate() {
        let good = [&good[..1], &good[1..4], &good[4..]][at];
        run("TLS handshakes", 200, 1 << 20, good, |bytes| {
            let _ = Client::connect(Script(bytes), b"localhost", &settings(newest));
        });
    }
    // Each message by itself, with the whole of its parser.
    let mut all = Vec::new();
    for flight in &good[1..] {
        all.extend(messages(flight));
    }
    for kind in [2, 11, 12, 13] {
        let good: Vec<_> = all.iter().filter(|raw| raw[0] == kind).cloned().collect();
        assert!(!good.is_empty(), "{kind}");
        run("TLS messages", 20_000, 1 << 18, &good, |bytes| {
            let Some(body) = bytes.get(4..) else {
                return;
            };
            if let Ok(reply) = Reply::parse(body) {
                let _ = reply.older_suite();
                let _ = server_hello(&reply, &[], None);
            }
            let _ = Shown::read(body, false, false);
            let _ = stapled(body);
            for by in [By::Curve, By::Field, By::Password] {
                let _ = Theirs::read(by, &mut &body[..]);
            }
        });
    }
}

/// The messages of TLS 1.3, which QUIC passes on without records.
#[test]
fn damaged_messages() {
    let mut site = Site::default();
    site.protocols = &[b"h3"];
    site.asks = true;
    let start = || {
        let settings = Settings {
            protocols: &[b"h3"],
            ..settings(Version::Tls13)
        };
        super::quic::Client::start(b"localhost", settings, b"\x01\x02\x40\x64").unwrap()
    };
    let mut server = fixture::quic::Server::new(&site, b"\x04\x01\x05".to_vec());
    let (_, events) = start();
    let mut sent = Vec::new();
    for event in events {
        if let quic::Event::Send(level, data) = event {
            sent.extend(server.read(level, &data).unwrap());
        }
    }
    let sent = sent.into_iter().filter_map(|event| match event {
        quic::Event::Send(_, data) => Some(data),
        _ => None,
    });
    let sent: Vec<_> = sent.collect();
    let [hello, rest] = &sent[..] else {
        panic!("{sent:?}");
    };
    // The size of the first message goes before both.
    let joined = |hello: &[u8]| {
        let size = (hello.len() as u16).to_be_bytes();
        [&size[..], hello, rest].concat()
    };
    let good = [joined(hello)];
    run("QUIC handshakes", 400, 1 << 20, &good, |bytes| {
        let Some((size, bytes)) = bytes.split_first_chunk::<2>() else {
            return;
        };
        let size = usize::from(u16::from_be_bytes(*size)).min(bytes.len());
        let (hello, rest) = bytes.split_at(size);
        let (mut own, _) = start();
        if own.read(Level::Initial, hello).is_ok() {
            let _ = own.read(Level::Handshake, rest);
            own.met();
        }
    });
    // A request for another hello, for a certificate, and a ticket.
    let retry = {
        let mut out = vec![3, 3];
        out.extend(hello::RETRY);
        out.extend([0, 0x13, 1, 0]);
        let ext = [
            extension(43, &[3, 4]),
            extension(44, &sized(2, b"cookie")),
            extension(51, &[0, 23]),
        ];
        out.extend(sized(2, &ext.concat()));
        out
    };
    let list = extension(13, &sized(2, &[4, 3, 8, 4]));
    let asked = [&[0][..], &sized(2, &list)].concat();
    let early = extension(42, &[0, 0, 64, 0]);
    let ticket = [
        &[0, 0, 28, 32, 1, 2, 3, 4, 2, 0, 1][..],
        &sized(2, b"a ticket"),
        &sized(2, &early),
    ]
    .concat();
    let staple = [&[1][..], &sized(3, &Staple::Good.answer())].concat();
    let own = [
        sized(3, b"a certificate"),
        sized(2, &extension(5, &staple)),
        sized(3, b"another one"),
        vec![0, 0],
    ];
    let shown = [vec![0], sized(3, &own.concat())].concat();
    let base = fixture::session();
    run(
        "TLS 1.3 messages",
        40_000,
        1 << 14,
        &[retry, asked, ticket, shown],
        |bytes| {
            if let Ok(reply) = Reply::parse(bytes) {
                let _ = retry_request(&reply, &[]);
            }
            let _ = request(bytes);
            let _ = Session::ticket(bytes, <[u8]>::to_vec, &base);
            let _ = base.clone().keeps(bytes);
            let _ = Shown::modern(bytes, true);
        },
    );
}

#[test]
fn damaged_records() {
    let twins = |id: u16| {
        let all = MODERN.iter().chain(&OLDER);
        let suite = *all.clone().find(|suite| suite.id == id).unwrap();
        if suite.by == By::Apart {
            let new = || Traffic::new(suite, vec![7; suite.bits / 8]);
            return (new(), new());
        }
        let pair = || Traffic::older(suite, &[7; 48], &[8; 64], id == 0xc009).1;
        (pair(), pair())
    };
    let ticket = message(
        4,
        &[
            &[0, 0, 28, 32, 1, 2, 3, 4, 1, 0][..],
            &sized(2, b"it"),
            &[0, 0],
        ]
        .concat(),
    );
    let update = message(24, &[1]);
    for id in [0x1301, 0x1303, 0xc02b, 0xcca9, 0xc023, 0xc009] {
        // Sealed records, whose damage no key opens.
        let modern = id < 0x1400;
        let mut sealed = Vec::new();
        let (mut theirs, _) = twins(id);
        for text in [&b"a reply"[..], b"", &[b'x'; 300]] {
            theirs.send(&mut sealed, 23, text).unwrap();
        }
        theirs.send(&mut sealed, 21, &[1, 0]).unwrap();
        // Records that the server sealed as they are: a kind, a size, and the text.
        let mut parts = vec![23, 5];
        parts.extend(b"hello");
        for (kind, text) in [(22, &ticket), (22, &update), (23, &vec![b'a'; 40])] {
            if modern || kind == 23 {
                parts.extend([kind, text.len() as u8]);
                parts.extend(text);
            }
        }
        parts.extend([21, 2, 1, 0]);
        let version = [Version::Tls12, Version::Tls13][usize::from(modern)];
        let read = |bytes: &[u8]| {
            let (tx, rx) = twins(id);
            let met = Met {
                session: fixture::blank(version, rx.suite),
                resumed: false,
                status: None,
                scheme: None,
                path: Vec::new(),
                asked: None,
                field: 0,
                short: false,
                exporter: None,
            };
            let mut own = Client::new(Script(bytes), tx, rx, met);
            let mut out = [0; 100];
            while own.read(&mut out).is_ok_and(|count| count > 0) {}
        };
        run("TLS records", 200, 1 << 18, &[sealed], read);
        run("TLS records from inside", 200, 1 << 18, &[parts], |bytes| {
            let (mut theirs, _) = twins(id);
            let mut sealed = Vec::new();
            let mut rest = bytes;
            while let [kind, size, more @ ..] = rest {
                let (text, more) = more.split_at(more.len().min(usize::from(*size)));
                theirs.send(&mut sealed, *kind, text).unwrap();
                rest = more;
            }
            read(&sealed);
        });
    }
}
