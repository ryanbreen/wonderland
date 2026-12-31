use super::*;

fn frame(data: &[u8]) -> Vec<u8> {
    [&u32::try_from(data.len()).unwrap().to_be_bytes()[..], data].concat()
}

#[test]
fn the_lines_that_name_filters() {
    let read = |line: &str| Filter::parse(line.as_bytes());
    let filter = read("one, S=inet:8891@localhost, F=T, T=C:1m;S:2s;R:3s;E:10m").unwrap();
    assert_eq!(filter.place, Place::Host("localhost".into(), 8891, false));
    assert_eq!(
        (
            filter.missing,
            filter.connect.as_secs(),
            filter.send.as_secs()
        ),
        (Missing::Later, 60, 2)
    );
    assert_eq!((filter.read.as_secs(), filter.end.as_secs()), (3, 600));
    // The first letter of a field is enough, and what is not there has its usual value.
    let filter = read("two, Socket=local:/run/f.sock,Flags=R").unwrap();
    assert_eq!(
        (filter.place, filter.missing),
        (Place::Local("/run/f.sock".into()), Missing::Refuse)
    );
    assert_eq!(
        (
            filter.connect.as_secs(),
            filter.read.as_secs(),
            filter.end.as_secs()
        ),
        (300, 10, 300)
    );
    assert_eq!(
        read("three, S=inet6:99@[::1]").unwrap().place,
        Place::Host("::1".into(), 99, true)
    );
    for wrong in [
        "",
        "a",
        "a, S",
        "a, S=/run/f",
        "a, S=local:run/f",
        "a, S=inet:8891",
        "a, S=inet:0@h",
        "a, S=inet:99@h, F=X",
        "a, S=inet:99@h, s=1",
        "a, S=inet:99@h, T=Q:1s",
        "a, S=inet:99@h, T=R:0s",
    ] {
        assert!(read(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn answers_in_the_words_of_a_filter() {
    let read = |text: &str| reply(text.as_bytes()).map(|reply| (reply.code, reply.text));
    let is = |code, text: &str| Some((code, text.to_string()));
    assert_eq!(
        read("550 5.7.9 own words 100%% sure\0"),
        is(550, "5.7.9 own words 100% sure")
    );
    assert_eq!(
        read("554-5.7.0 one\r\n554 5.7.0 two\0"),
        is(554, "5.7.0 one\n5.7.0 two")
    );
    assert_eq!(read("550 no code\0"), is(550, "5.0.0 no code"));
    for wrong in [
        "",
        "250 2.0.0 fine\0",
        "55\0",
        "550-a\r\nMAIL FROM:<x>\0",
        "5\u{e9}0 x\0",
    ] {
        assert_eq!(read(wrong), None, "{wrong:?}");
    }
}

/// What the header is after these changes, as the original made it of the same ones.
#[test]
fn changes_of_the_header() {
    let after = |changes: &[&[u8]]| {
        let line = |text: &str, added| Field::new(text.into(), added);
        let mut fields = vec![
            line("Received: x", true),
            line("X-B: b1", false),
            line("X-B: b2", false),
            line("X-B: b3", false),
            line("S: s", false),
        ];
        for data in changes {
            assert!(alter(
                &mut fields,
                &change(data[0], &data[1..]).unwrap(),
                false
            ));
        }
        let left = fields
            .into_iter()
            .filter(|field| !field.gone)
            .map(|field| String::from_utf8(field.text).unwrap());
        left.collect::<Vec<_>>().join("|")
    };
    let del1 = b"m\0\0\0\x01x-b\0\0";
    let del2 = b"m\0\0\0\x02X-B\0\0";
    assert_eq!(after(&[del1, del1]), "Received: x|X-B: b2|X-B: b3|S: s");
    assert_eq!(after(&[del1, del2]), "Received: x|X-B: b3|S: s");
    assert_eq!(
        after(&[del1, b"m\0\0\0\x01X-B\0new\0"]),
        "Received: x|X-B: new|X-B: b2|X-B: b3|S: s"
    );
    assert_eq!(
        after(&[b"m\0\0\0\0X-B\0zero\0"]),
        "Received: x|X-B: zero|X-B: b2|X-B: b3|S: s"
    );
    assert_eq!(
        after(&[b"m\0\0\0\x09X-B\0nine\0"]),
        "Received: x|X-B: nine|X-B: b1|X-B: b2|X-B: b3|S: s"
    );
    assert_eq!(
        after(&[b"m\0\0\0\x01received\0mine\0"]),
        "Received: x|X-B: b1|X-B: b2|X-B: b3|S: s|received: mine"
    );
    assert_eq!(
        after(&[b"hX-B\0b4\0", b"hN\0\0"]),
        "Received: x|X-B: b4|X-B: b1|X-B: b2|X-B: b3|S: s|N: "
    );
    assert_eq!(
        after(&[
            b"i\0\0\0\0A\0a\0",
            b"i\0\0\0\x02B\0b\0",
            b"i\0\0\0\x63C\0c\0"
        ]),
        "A: a|Received: x|B: b|X-B: b1|X-B: b2|X-B: b3|S: s|C: c"
    );
    // Whatever a value holds, it stays in its field.
    assert_eq!(
        after(&[
            del1,
            del2,
            b"m\0\0\0\x03X-B\0\0",
            b"hA\0one\r\nBcc: two\n\n\n\tthree\r\0"
        ]),
        "Received: x|S: s|A: one\r\n Bcc: two\r\n\tthree"
    );
    let mut none = Vec::new();
    for name in [&b""[..], b"A B", b"A:", b"A\nB"] {
        assert!(!alter(
            &mut none,
            &Change::Add(None, name.into(), b"v".into()),
            false
        ));
    }
    // Lines that are too long for the queue are folded.
    let long = field(
        b"X",
        &[b"word ".repeat(300), b"y".repeat(3000)].concat(),
        true,
    );
    assert!(
        long.split(|&b| b == b'\n')
            .all(|line| line.len() <= LINE + 1),
        "{}",
        long.escape_ascii()
    );
    let parsed = crate::message::parse(
        &mut &[&long[..], b"\r\n\r\n"].concat()[..],
        Vec::new(),
        false,
        true,
    )
    .unwrap();
    assert_eq!((parsed.headers.len(), parsed.first), (1, None));
}

/// A channel to a filter that gives these bytes and then goes.
fn channel(answers: Vec<u8>) -> Channel {
    let filter = Filter::parse(b"f, S=local:/none, T=R:2s;E:2s").unwrap();
    let (near, mut far) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let _ = far.write_all(&answers);
        let _ = far.shutdown(std::net::Shutdown::Write);
        let _ = io::copy(&mut far, &mut io::sink());
    });
    Channel {
        link: Some(Box::new(near)),
        acts: act::ALL,
        inside: true,
        ..Channel::open(filter)
    }
}
fn run(answers: Vec<u8>) -> io::Result<(Answer, Work)> {
    let fields = [Field::new(b"Subject: s".into(), false)];
    let mut text = Saved::from(b"Subject: s\n\nbody\n").unwrap();
    let mut left = ALL_CHANGES;
    channel(answers).message(&fields, &mut text, 12, (1000, &mut left), &Macros::default(), &|_| None)
}

/// A filter hears only what its version has a word for.
#[test]
fn the_steps_of_an_older_filter() {
    let steps = |version: u8| {
        let said = [&b"O\0\0\0"[..], &[version], b"\0\0\0\0\0\0\0\0"].concat();
        let mut open = channel(frame(&said));
        open.agree().map(|()| (open.steps & step::NO_UNKNOWN != 0, open.steps & step::NO_DATA != 0)).ok()
    };
    let expected = [None, Some((true, true)), Some((false, true)), Some((false, false)), Some((false, false))];
    assert_eq!([1, 2, 3, 4, 6].map(steps), expected);
}

/// What a filter asks for has a limit in all, and not only one for each part of it.
#[test]
fn what_a_filter_may_cost() {
    let mut open = channel(frame(b"O\0\0\0\x06\0\0\x01\xff\0\0\0\0\0\0\0\0j i j j,i\0"));
    open.agree().unwrap();
    assert_eq!(open.lists[0], Some(vec!["j".to_string(), "i".into()]));
    let first = open.told(Stage::Connect, b'C', &Macros::default(), &|_| Some("x".repeat(MACROS / 2 - 100)));
    assert!((MACROS - 300..MACROS + 10).contains(&first.unwrap().len()));
    let more = open.told(Stage::Connect, b'C', &Macros::default(), &|_| Some("x".repeat(MACROS / 2)));
    assert!(more.is_err());

    let field = |size: usize| frame(&[&b"hA\0"[..], &b"x".repeat(size), b"\0"].concat());
    let costs = |fields: &[Vec<u8>], left: &mut usize| {
        let answers = [frame(b"c").repeat(3), fields.concat(), frame(b"c")].concat();
        let mut text = Saved::from(b"\n\nbody\n").unwrap();
        let fields = [Field::new(b"Subject: s".into(), false)];
        let done = channel(answers).message(&fields, &mut text, 1, (1000, left), &Macros::default(), &|_| None);
        done.map(|(_, work)| work.changes.len()).ok()
    };
    let mut left = ALL_CHANGES;
    let large = field(60_000);
    assert_eq!(costs(&vec![large.clone(); 16], &mut left), Some(16));
    assert_eq!(costs(&vec![large.clone(); 18], &mut ALL_CHANGES.clone()), None);
    // Many small ones cost what it takes to keep them.
    assert_eq!(costs(&vec![field(0); CHANGES / 64], &mut ALL_CHANGES.clone()), None);
    // All filters of a message share the rest.
    assert!(ALL_CHANGES - left > 960_000);
    left = 60_000;
    assert_eq!(costs(&[large], &mut left), None);
    assert_eq!(costs(&[field(100)], &mut left), Some(1));
}

#[test]
fn a_message_goes_to_a_filter() {
    let go = frame(b"c").repeat(3);
    let end = |more: &[&[u8]]| {
        run([
            &go[..],
            &more
                .iter()
                .map(|data| frame(data))
                .collect::<Vec<_>>()
                .concat(),
        ]
        .concat())
    };
    let (answer, mut work) = end(&[
        b"p",
        b"hA\0a\0",
        b"bnew\r",
        b"\x62\n.dot\rx",
        b"-<a@b>\0",
        b"c",
    ])
    .unwrap();
    assert_eq!((answer, work.changes.len()), (Answer::Go, 2));
    let mut body = Vec::new();
    work.body.as_mut().unwrap().rest(0, &mut body).unwrap();
    assert_eq!(body, b"new\n.dot\nx\n");
    assert_eq!(end(&[b"b", b"r"]).unwrap().0, Answer::Refuse);
    // Without a last word, or with one that has no meaning, nothing of it counts.
    for wrong in [
        &[&b"hA\0a\0"[..]][..],
        &[b"z"],
        &[b"hA\0a"],
        &[b"m\0\0A\0a\0"],
        &[&[b'b'; 1002], b"c"],
    ] {
        assert!(end(wrong).is_err(), "{wrong:?}");
    }
    let mut poor = channel([go.clone(), frame(b"hA\0a\0"), frame(b"c")].concat());
    poor.acts = act::BODY;
    let mut text = Saved::from(b"\n\nbody\n").unwrap();
    let fields = [Field::new(b"Subject: s".into(), false)];
    assert!(poor
        .message(&fields, &mut text, 1, (1000, &mut ALL_CHANGES.clone()), &Macros::default(), &|_| None)
        .is_err());
}

/// Damaged answers end the talk with an error, or mean something else, and nothing worse.
#[test]
fn damaged_answers() {
    let good = [
        frame(b"c").repeat(3),
        frame(b"hX-New\0new\0"),
        frame(b"m\0\0\0\x01Subject\0\0"),
        frame(b"2a@b.example\0NOTIFY=NEVER\0"),
        frame(b"bnew body\r\n"),
        frame(b"qodd\0"),
        frame(b"y550 5.7.9 no\0"),
    ]
    .concat();
    assert!(run(good.clone()).is_ok());
    let mut seed = 1u32;
    let mut next = |most: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % most
    };
    for _ in 0..400 {
        let mut text = good.clone();
        for _ in 0..=next(3) {
            let at = next(text.len());
            match next(4) {
                0 => text[at] = next(256) as u8,
                1 => drop(text.remove(at)),
                2 => text.insert(at, next(256) as u8),
                _ => text.truncate(at + 1),
            }
        }
        if let Ok((_, work)) = run(text) {
            let mut fields = vec![Field::new(b"Subject: s".into(), false)];
            for change in work.changes {
                alter(&mut fields, &change, false);
            }
            assert!(fields.iter().all(|field| crate::message::is_field(
                field.text.split(|&b| b == b'\r').next().unwrap()
            )));
        }
        let mut open = channel(frame(
            &[
                &b"O\0\0\0\x06\0\0\x01\xff\0\0\x04\0\0\0\0\x03j i\0"[..],
                &[next(256) as u8],
            ]
            .concat(),
        ));
        let _ = open.agree();
    }
}
