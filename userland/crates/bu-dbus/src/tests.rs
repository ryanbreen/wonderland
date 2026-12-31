use super::*;
use std::{
    io::{BufRead, BufReader},
    thread,
};

fn message(body: Vec<Value>) -> Message {
    Message {
        serial: 7,
        path: Some("/org/example".into()),
        interface: Some("org.example.One".into()),
        member: Some("Do".into()),
        destination: Some("org.example".into()),
        body,
        ..Message::default()
    }
}

fn some() -> Vec<Value> {
    let pair = |k: &str, v: Value| Value::Entry(Box::new((k.into(), v.variant())));
    vec![
        Value::Byte(1),
        true.into(),
        Value::I16(-2),
        Value::U16(3),
        (-4).into(),
        5u32.into(),
        (-6i64).into(),
        7u64.into(),
        Value::F64(0.5),
        "text \u{20ac}".into(),
        Value::Path("/a/b_1".into()),
        Value::Signature("a{sv}".into()),
        Value::Bytes(b"\0\x01bytes".to_vec()),
        Value::strings(["one", ""]),
        Value::Array("t".into(), vec![]),
        Value::Array(
            "{sv}".into(),
            vec![
                pair("a", 1u64.into()),
                pair("b", Value::Struct(vec!["c".into()])),
            ],
        ),
        Value::Struct(vec![1u32.into(), Value::strings(["x"]).variant()]),
    ]
}

#[test]
fn values_are_the_bytes_of_the_specification() {
    // "Marshalling basic types": three strings in sequence. "Marshalling containers": an array of
    // one 64-bit number, big-endian, and a variant with one.
    let strings = message(vec!["foo".into(), "+".into(), "bar".into()]);
    let bytes = strings.write().unwrap();
    let body = b"\x03\0\0\0foo\0\x01\0\0\0+\0\0\0\x03\0\0\0bar\0";
    assert!(bytes.ends_with(body), "{}", bytes.escape_ascii());

    // The header is that of a signal with the path /a, the interface a.b, and the member c.
    let read = |signature: &[u8], body: &[u8]| {
        let mut fields = b"\x01\x01o\0\0\0\0\x02/a\0\0\0\0\0\0".to_vec();
        fields.extend(b"\x02\x01s\0\0\0\0\x03a.b\0\0\0\0\0");
        fields.extend(b"\x03\x01s\0\0\0\0\x01c\0\0\0\0\0\0\0");
        fields.extend(b"\x08\x01g\0");
        fields.push(signature.len() as u8);
        fields.extend(signature);
        fields.push(0);
        let mut bytes = vec![b'B', 4, 0, 1];
        bytes.extend((body.len() as u32).to_be_bytes());
        bytes.extend(9u32.to_be_bytes());
        bytes.extend((fields.len() as u32).to_be_bytes());
        bytes.extend(fields);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes.extend(body);
        Message::read(&bytes)
    };
    let five = [0, 0, 0, 0, 0, 0, 0, 5];
    let array = [&[0, 0, 0, 8, 0, 0, 0, 0][..], &five].concat();
    let found = read(b"at", &array).unwrap();
    assert_eq!((found.serial, found.kind), (9, Kind::Signal));
    assert_eq!(found.member.as_deref(), Some("c"));
    assert_eq!(found.body, [Value::Array("t".into(), vec![5u64.into()])]);
    let variant = [&[1, b't', 0, 0, 0, 0, 0, 0][..], &five].concat();
    let found = read(b"v", &variant).unwrap();
    assert_eq!(found.body, [Value::from(5u64).variant()]);
    // Padding that is not zero, a truth value of 2, and a body that goes on.
    let bad = [&[1, b't', 0, 0, 0, 0, 0, 1][..], &five].concat();
    assert!(read(b"v", &bad).is_err());
    assert!(read(b"b", &[0, 0, 0, 2]).is_err());
    assert!(read(b"y", &[1, 2]).is_err());
}

#[test]
fn messages_come_back_as_they_were() {
    let sent = message(some());
    assert_eq!(Message::read(&sent.write().unwrap()), Ok(sent));
}

#[test]
fn signatures_have_their_limits() {
    let deep = |n: usize, open: &str, close: &str| open.repeat(n) + "i" + &close.repeat(n);
    for good in ["", "a{sv}", "a(ssssssouso)", "aay", "v(i(ii))"] {
        assert_eq!(valid_signature(good), Ok(()), "{good}");
    }
    assert_eq!(valid_signature(&deep(32, "a", "")), Ok(()));
    assert_eq!(valid_signature(&deep(32, "(", ")")), Ok(()));
    let long = "i".repeat(256);
    for bad in [
        "a",
        "(",
        "()",
        ")",
        "{sv}",
        "a{vs}",
        "a{s}",
        "a{svv}",
        "r",
        "ii)",
        &deep(33, "a", ""),
        &deep(33, "(", ")"),
        &long,
    ] {
        assert!(valid_signature(bad).is_err(), "{bad}");
    }
    // A variant in a variant has no type that tells its depth.
    let mut value = Value::Byte(1);
    (0..70).for_each(|_| value = std::mem::replace(&mut value, Value::Byte(0)).variant());
    assert!(message(vec![value]).write().is_err());
    for (path, good) in [
        ("/", true),
        ("/a/B_2", true),
        ("", false),
        ("a", false),
        ("/a/", false),
        ("//a", false),
        ("/a-b", false),
    ] {
        assert_eq!(valid_path(path), good, "{path}");
    }
}

#[test]
fn damaged_messages_end() {
    let units = (0..4).map(|n| {
        Value::Struct(vec![
            Value::Str(format!("{n}.service")),
            n.into(),
            Value::Path("/o".into()),
        ])
    });
    let list = Value::Array("(sio)".into(), units.collect());
    let good = [message(some()), message(vec![list]), message(vec![])];
    let good: Vec<_> = good.iter().map(|m| m.write().unwrap()).collect();
    bu_damage::run("bu-dbus", 200_000, 1 << 20, &good, |bytes| {
        if let Ok(message) = Message::read(bytes) {
            // What is read can be written, unless it is of a type that nobody sends.
            message.write().unwrap();
        }
    });
}

#[test]
fn addresses() {
    let paths = |address: &str| {
        let found = sockets(address).into_iter();
        let path = |s: SocketAddr| s.as_pathname().map(|p| p.display().to_string());
        found.map(path).collect::<Vec<_>>()
    };
    let one = |path: &str| vec![Some(path.to_owned())];
    assert_eq!(paths("unix:path=/run/x,guid=00"), one("/run/x"));
    assert_eq!(paths("unix:guid=00,path=/run/a%20b"), one("/run/a b"));
    assert_eq!(paths("tcp:host=a,port=1;unix:path=/b"), one("/b"));
    assert_eq!(paths("unix:path=/a%2"), []);
    #[cfg(target_os = "linux")]
    assert_eq!(paths("unix:abstract=x"), [None]);
}

/// The next message that a client sent.
fn read(from: &mut impl Read) -> Message {
    let mut start = [0; wire::START];
    from.read_exact(&mut start).unwrap();
    let mut bytes = start.to_vec();
    bytes.resize(wire::length(&start).unwrap(), 0);
    from.read_exact(&mut bytes[wire::START..]).unwrap();
    Message::read(&bytes).unwrap()
}

/// The calls that came, and the socket, which is open until somebody asks for this.
type Served = (Vec<Message>, UnixStream);

/// The other end: it logs a client in, and gives each answer in its turn.
fn server(answers: Vec<Vec<Message>>) -> (UnixStream, thread::JoinHandle<Served>) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let work = move || {
        let mut from = BufReader::new(theirs.try_clone().unwrap());
        let mut to = theirs;
        let mut line = Vec::new();
        from.read_until(b'\n', &mut line).unwrap();
        let uid = bu_sys::user_ids().1.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(line, format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes());
        // The end of a line can come alone.
        to.write_all(b"OK 0123456789abcdef0123456789abcdef\r")
            .unwrap();
        to.write_all(b"\n").unwrap();
        line.clear();
        from.read_until(b'\n', &mut line).unwrap();
        assert_eq!(line, b"BEGIN\r\n");
        let mut calls = Vec::new();
        for answer in answers {
            let call = read(&mut from);
            for mut message in answer {
                if message.kind != Kind::Signal {
                    message.reply = message.reply.or(Some(call.serial));
                }
                // In two parts, as a socket may give them.
                let bytes = message.write().unwrap();
                let (a, b) = bytes.split_at(bytes.len() / 2);
                to.write_all(a).unwrap();
                to.write_all(b).unwrap();
            }
            calls.push(call);
        }
        (calls, to)
    };
    (ours, thread::spawn(work))
}

#[test]
fn calls_and_signals_find_their_places() {
    let signal = Message {
        kind: Kind::Signal,
        ..message(vec!["done".into()])
    };
    let good = Message {
        kind: Kind::Return,
        serial: 1,
        body: vec![Value::Array(
            "{sv}".into(),
            vec![Value::Entry(Box::new((
                "A".into(),
                Value::U32(3).variant(),
            )))],
        )],
        ..Message::default()
    };
    // An answer to another call is not ours.
    let other = Message {
        reply: Some(99),
        body: vec![],
        ..good.clone()
    };
    let bad = Message {
        kind: Kind::Error,
        serial: 2,
        error: Some("org.example.Error.NoSuchThing".into()),
        body: vec!["There is none.".into()],
        ..Message::default()
    };
    let (stream, thread) = server(vec![vec![signal, other, good], vec![bad]]);
    let mut bus = Bus::open(stream).unwrap();
    let object = Object {
        at: "org.example",
        path: "/x",
        interface: "org.example.One",
    };
    let of = Object {
        path: "/org",
        ..object
    };
    bus.listen(Watch { of, below: true }).unwrap();
    let all = bus.all(object).unwrap();
    assert_eq!(all, [("A".to_owned(), Value::U32(3))]);
    bus.interactive = true;
    let error = bus
        .call(object, "Do", vec![Value::strings(["a"])])
        .unwrap_err();
    assert_eq!(
        (error.name(), error.to_string().as_str()),
        ("NoSuchThing", "There is none.")
    );
    let found = bus.signal(None).unwrap().unwrap();
    assert_eq!(found.body, ["done".into()]);
    let soon = Instant::now() + Duration::from_millis(20);
    let (calls, _) = thread.join().unwrap();
    // The other end is gone, and that is no answer.
    assert!(bus.signal(Some(soon)).is_err());
    assert_eq!(calls[0].member.as_deref(), Some("GetAll"));
    assert_eq!(calls[0].body, ["org.example.One".into()]);
    assert_eq!((calls[0].flags, calls[1].flags), (0, INTERACTIVE));
    assert_eq!(
        calls[1].destination, None,
        "a program without a bus has no name"
    );
}

/// On a bus everybody can send a signal to everybody, and an answer with a number that is guessed.
#[test]
fn only_the_owner_of_a_name_is_heard() {
    let from = |sender: &str, body: &str| Message {
        serial: 1,
        sender: Some(sender.into()),
        body: vec![body.into()],
        ..Message::default()
    };
    let answer = |sender: &str, body: &str| Message {
        kind: Kind::Return,
        ..from(sender, body)
    };
    let signal = |sender: &str, path: &str, body: &str| Message {
        kind: Kind::Signal,
        path: Some(path.into()),
        interface: Some("org.example.One".into()),
        member: Some("Done".into()),
        ..from(sender, body)
    };
    let owner = |old: &str, new: &str| Message {
        interface: Some(BUS.into()),
        member: Some(CHANGED.into()),
        body: vec!["org.example".into(), old.into(), new.into()],
        ..signal(BUS, BUS_PATH, "")
    };
    let (stream, thread) = server(vec![
        vec![answer(BUS, ":1.9")],
        // Both questions about the name.
        vec![answer(BUS, "")],
        vec![answer(BUS, ":1.1")],
        vec![answer(BUS, "")],
        vec![
            answer(":1.666", "forged"),
            signal(":1.666", "/x", "forged"),
            signal(":1.1", "/y", "elsewhere"),
            signal(":1.1", "/x", "real"),
            // One of the same name on the bus itself, from somebody else than the bus.
            Message {
                sender: Some(":1.666".into()),
                ..owner(":1.1", ":1.666")
            },
            answer(":1.1", "real"),
            owner(":1.1", ""),
            signal(":1.1", "/x", "gone"),
            owner("", ":1.2"),
            signal(":1.1", "/x", "late"),
            signal(":1.2", "/x", "new"),
        ],
    ]);
    let mut bus = Bus::over(stream).unwrap();
    let of = Object {
        at: "org.example",
        path: "/x",
        interface: "org.example.One",
    };
    bus.listen(Watch { of, below: false }).unwrap();
    assert_eq!(bus.call(of, "Do", vec![]).unwrap(), ["real".into()]);
    let mut next = || bus.signal(None).unwrap().unwrap();
    assert_eq!(next().body, ["real".into()]);
    assert!(lost(&next()));
    let soon = Instant::now() + Duration::from_secs(20);
    assert!(bus.back(of.at, soon).unwrap());
    assert_eq!(bus.signal(None).unwrap().unwrap().body, ["new".into()]);
    thread.join().unwrap();
}

#[test]
fn the_bus_belongs_to_root_or_to_its_own_account() {
    let dir = env::temp_dir().join(format!("bu-dbus-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("bus");
    fs::write(&socket, "").unwrap();
    let me = fs::metadata(&socket).unwrap().uid();
    let other = me + 1;
    let speaks = |uid, nobody| speaks(uid, &socket, &[me, other], nobody);
    assert!(speaks(me, None));
    // An account with the right name, whose socket this is not.
    assert!(!speaks(other, None));
    assert!(!speaks(other, Some(other)));
    // In a space of users without root, all others have one number.
    assert!(super::speaks(me, &socket, &[], Some(me)));
    assert!(!super::speaks(me, &socket, &[], None));
    fs::remove_dir_all(&dir).unwrap();
    for (map, without) in [
        ("         0          0 4294967295\n", false),
        ("      1000       1000          1\n", true),
        (
            "      1000       1000          1\n         0     100000       1000\n",
            false,
        ),
        ("", false),
    ] {
        assert_eq!(without_root(map), without, "{map}");
    }
}

#[test]
fn a_bus_that_does_not_read_is_given_up() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(b"OK 00\r\n").unwrap();
    let mut bus = Bus::open(ours).unwrap();
    bus.timeout = Duration::from_millis(50);
    let object = Object {
        at: "org.example",
        path: "/x",
        interface: "org.example.One",
    };
    let long = "x".repeat(8 << 20);
    let error = bus.call(object, "Do", vec![(*long).into()]).unwrap_err();
    assert!(matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::TimedOut));
}

#[test]
fn a_login_that_is_refused_ends() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let thread = thread::spawn(move || {
        theirs.write_all(b"REJECTED EXTERNAL\r\n").unwrap();
        let mut all = Vec::new();
        theirs.read_to_end(&mut all).unwrap();
        all
    });
    let error = Bus::open(ours).err().unwrap();
    assert!(matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::PermissionDenied));
    assert!(thread.join().unwrap().starts_with(b"\0AUTH EXTERNAL "));
}
