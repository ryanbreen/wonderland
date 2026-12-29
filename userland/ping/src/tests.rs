use crate::{
    options::{self, Options, Parsed},
    report::{loss, reply_time, Times},
    run::{payload, quotation, resolve, start, Next, Progress, Request, Run, Schedule},
    show,
};
use bu_inet::{echo::Sent, Family};
use bu_sys::icmp6::{Message, Socket};
use std::{
    ffi::{OsStr, OsString},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};

fn options(args: &[&str], root: bool) -> Result<Options, String> {
    let args: Vec<OsString> = args.iter().chain(&["::1"]).map(OsString::from).collect();
    match options::parse(&args, Family::Any, root) {
        Ok(Parsed::Run(o)) => Ok(*o),
        Ok(_) => panic!("help or version"),
        Err(stop) => Err(format!("{}: {}", stop.status, stop.reason.display())),
    }
}

/// What the schedule asks for this long after the last of the requests.
fn after(args: &[&str], sent: u64, received: u64, errors: u64, rtt: u64, wait: u64) -> String {
    let o = options(args, true).unwrap();
    let last = Instant::now();
    let mut progress = Progress {
        sent,
        received,
        errors,
        answered: received,
        last: Some(last),
        ..Progress::default()
    };
    if received > 0 {
        progress.times.add(rtt * 1000);
    }
    match Schedule::new(&o, true).next(&progress, last + Duration::from_millis(wait)) {
        Next::Send => "send".into(),
        Next::Finish => "finish".into(),
        Next::Wait(None) => "wait".into(),
        Next::Wait(Some(at)) => format!("wait {}", (at - last).as_millis()),
    }
}

#[test]
fn the_wait_after_the_last_request_depends_on_the_replies() {
    // Observed: without a reply -W counts, and with one twice the round trip
    // or the interval, whichever is longer.
    assert_eq!(after(&["-c2", "-W3"], 2, 0, 0, 0, 0), "wait 3000");
    assert_eq!(after(&["-c2", "-W3"], 2, 0, 0, 0, 3000), "finish");
    assert_eq!(after(&["-c2", "-W0"], 2, 0, 0, 0, 99_000), "wait");
    assert_eq!(after(&["-c2", "-W3", "-i.4"], 2, 1, 0, 1, 0), "wait 400");
    assert_eq!(after(&["-c2", "-W3", "-i.4"], 2, 1, 0, 300, 0), "wait 600");
}

#[test]
fn a_run_ends_at_its_count_or_with_a_deadline_at_the_first_error() {
    assert_eq!(after(&["-c2"], 2, 1, 1, 1, 0), "finish");
    assert_eq!(after(&["-c2"], 1, 0, 1, 1, 0), "wait 1000");
    assert_eq!(after(&["-c2", "-w9"], 2, 1, 0, 1, 1000), "send");
    assert_eq!(after(&["-c2", "-w9"], 1, 0, 1, 1, 0), "finish");
    assert_eq!(after(&[], 9, 0, 9, 1, 0), "wait 1000");
}

#[test]
fn floods_and_adaptive_runs_wait_for_the_reply() {
    assert_eq!(after(&["-f"], 1, 1, 0, 1, 0), "send");
    assert_eq!(after(&["-f"], 2, 1, 0, 1, 0), "wait 10");
    assert_eq!(after(&["-A"], 2, 1, 0, 1, 10), "wait 1000");
    assert_eq!(after(&["-l3"], 2, 0, 0, 0, 0), "send");
    assert_eq!(after(&["-l3"], 3, 0, 0, 0, 0), "wait 1000");
}

#[test]
fn figures_have_the_precision_of_the_reference() {
    let shown = [
        (943, "0.943"),
        (1624, "1.62"),
        (15_978, "16.0"),
        (150_052, "150"),
        (1_035_986, "1036"),
    ];
    for (micros, text) in shown {
        assert_eq!(reply_time(micros, false), text);
    }
    assert_eq!(reply_time(1_200_804, true), "1200.804");
    for (sent, received, text) in [
        (1, 1, "0"),
        (3, 2, "33.3333"),
        (2, 1, "50"),
        (0, 0, "0"),
        (4, 0, "100"),
    ] {
        assert_eq!(loss(sent, received), text);
    }
    let mut times = Times::default();
    [23, 62, 52].into_iter().for_each(|time| times.add(time));
    assert_eq!(times.summary(), "0.023/0.045/0.062/0.016");
    let mut times = Times::default();
    [31, 37, 107].into_iter().for_each(|time| times.add(time));
    assert_eq!(times.status(), "0.031/0.058/0.041/0.107");
}

#[test]
fn bad_operands_get_the_message_and_status_of_the_reference() {
    for (args, reason) in [
        (["-c", "1x"], "1: invalid argument: '1x'"),
        (
            ["-c", "0"],
            "1: invalid argument: '0': out of range: 1 <= value <= 9223372036854775807",
        ),
        (
            ["-c", "99999999999999999999"],
            "1: invalid argument: '99999999999999999999': Numerical result out of range",
        ),
        (
            ["-T", "tsprespec"],
            "2: option -T tsprespec is not supported",
        ),
        (["-i", "-1"], "2: bad timing interval: -1"),
        (["-W", "2147484"], "2: bad linger time: 2147484"),
        (
            ["-Q", "0x100"],
            "2: the decimal value of TOS bits must be in range 0-255: 256",
        ),
        (
            ["-p", "zz"],
            "2: patterns must be specified as hex digits: zz",
        ),
        (["-M", "bad"], "2: invalid -M argument: bad"),
        (
            ["-l", "4"],
            "2: cannot set preload to value greater than 3: 4",
        ),
    ] {
        assert_eq!(options(&args, false).err().as_deref(), Some(reason));
    }
    let o = options(&["-i", "1x", "-p", "fff", "-c", " 010"], false).unwrap();
    assert_eq!(
        (o.interval, o.count),
        (Some(Duration::from_secs(1)), Some(10))
    );
    assert_eq!(o.pattern.as_deref(), Some(&[0xff, 0x0f][..]));
    assert_eq!(o.warnings[0], "option argument contains garbage: x");
}

/// ping6(1) gives these outcomes for the values of -i and -W.
#[test]
fn text_after_the_seconds_is_a_warning_and_other_bad_seconds_are_errors() {
    let warned = |text: &str| Some(format!("option argument contains garbage: {text}"));
    for (value, time, warning) in [
        ("0.5", Duration::from_millis(500), None),
        ("1x", Duration::from_secs(1), warned("x")),
        ("invalid", Duration::ZERO, warned("invalid")),
    ] {
        let o = options(&["-W", value, "-i", value], false).unwrap();
        // No time at all leaves the wait for a reply without a limit.
        assert_eq!(
            (o.linger, o.interval),
            (Some(time).filter(|time| !time.is_zero()), Some(time)),
            "{value}"
        );
        assert_eq!(o.warnings.first(), warning.as_ref(), "{value}");
    }
    for value in ["", "-1", "-1x", "nan", "info", "2147483.648"] {
        assert_eq!(
            options(&["-W", value], false).err(),
            Some(format!("2: bad linger time: {value}"))
        );
        assert_eq!(
            options(&["-i", value], false).err(),
            Some(format!("2: bad timing interval: {value}"))
        );
    }
}

#[test]
fn a_host_needs_an_address_of_its_family() {
    let reason = |host: &str, family| {
        let stop = resolve(OsStr::new(host), family).err();
        stop.map(|stop| stop.reason.into_string().unwrap().split_off(host.len()))
    };
    let (wrong, unknown) = (
        ": Address family for hostname not supported".to_owned(),
        ": Name or service not known".to_owned(),
    );
    for host in ["::1", "::1%1"] {
        assert_eq!(reason(host, Family::Any), None);
        assert_eq!(reason(host, Family::V4).as_ref(), Some(&wrong));
    }
    // The short forms of inet_aton(3) are addresses too.
    for host in ["127.0.0.1", "127.1", "0x7f000001"] {
        assert_eq!(reason(host, Family::Any), None);
        assert_eq!(reason(host, Family::V6).as_ref(), Some(&wrong));
    }
    // An interface's name is a scope for a link-local address only.
    for host in ["", "::z", "::1%lo", "::1%nosuch"] {
        assert_eq!(reason(host, Family::Any).as_ref(), Some(&unknown));
    }
}

/// The largest payload, which depends on the address and on the options.
#[test]
fn a_payload_fits_its_packet() {
    let most = |args: &[&str], six| options(args, false).unwrap().most(six);
    assert_eq!(
        (most(&[], true), most(&["-R"], true), most(&[], false)),
        (65527, 65527, 65507)
    );
    assert_eq!(
        (most(&["-R"], false), most(&["-T", "tsandaddr"], false)),
        (65467, 65467)
    );
}

/// Seen of the reference with replies that a program of our own made up.
#[test]
fn the_options_of_a_reply_are_shown_as_the_reference_does() {
    let mut route = Vec::new();
    let mut shown = |options: &[u8]| {
        let mut text = Vec::new();
        show::options(&mut text, options, &mut route, |ip| {
            ip.to_string().into_bytes()
        });
        String::from_utf8(text).unwrap()
    };
    let recorded = [1, 7, 11, 12, 10, 1, 0, 1, 10, 1, 1, 2];
    assert_eq!(shown(&recorded), "\nRR: \t10.1.0.1\n\t10.1.1.2\n");
    assert_eq!(shown(&recorded), "\t(same route)");
    assert_eq!(shown(&[1, 1, 82, 4, 0, 0]), "\nNOP\nNOP\nunknown option 52");
    // The high bit marks a time that does not count from midnight UT.
    let times = |state: u8, words: &[u32]| {
        let length = 4 + 4 * words.len() as u8;
        let mut option = vec![68, length, length + 1, state];
        words
            .iter()
            .for_each(|word| option.extend(word.to_be_bytes()));
        option
    };
    let text = "\nTS: \t1000 absolute\n\t10\n\t-16\n\t30\nUnrecorded hops: 1\n";
    assert_eq!(shown(&times(0x10, &[1000, 1010, 994, 1024])), text);
    let odd = |time: u32| time | 1 << 31;
    let text = "\nTS: \t1000 absolute not-standard\n\t10 not-standard\n\t1030 absolute\n\t-10 not-standard\n";
    assert_eq!(
        shown(&times(0, &[odd(1000), odd(1010), 1030, odd(1000)])),
        text
    );
    let router = u32::from(Ipv4Addr::new(10, 1, 0, 1));
    assert_eq!(
        shown(&times(1, &[router, 7])),
        "\nTS: \t10.1.0.1\t7 absolute\n"
    );
    // Lengths that reach past the end.
    for broken in [
        &[7][..],
        &[7, 1],
        &[7, 39, 40, 0],
        &[68, 4, 200, 0],
        &[82, 0],
    ] {
        shown(broken);
    }
}

/// A host without an error queue hands over the error as a message.
#[test]
fn an_error_as_a_message_names_the_request_that_it_quotes() {
    let mut data = vec![3, 4, 0, 0, 0, 0, 5, 20];
    data.extend([
        0x45, 0, 0, 84, 0, 0, 0, 0, 1, 1, 0, 0, 10, 1, 0, 2, 10, 1, 3, 2,
    ]);
    data.extend([8, 0, 0, 0, 0x12, 0x34, 0, 7]);
    let (error, request) = quotation(&data, false).unwrap();
    assert_eq!(
        (error.target, error.info),
        (IpAddr::from([10, 1, 3, 2]), 1300)
    );
    assert_eq!(request, Some((0x1234, 7)));
    assert!(quotation(&data[..30], false).unwrap().1.is_none());
    assert!((0..28).all(|length| quotation(&data[..length], false).is_none()));
}

/// The whole command against this host's own loopback, where it may.
#[test]
fn loopback_answers_and_a_changed_payload_is_noticed() {
    for (host, sizes) in [
        ("::1", "56 data bytes"),
        ("127.0.0.1", "56(84) bytes of data."),
    ] {
        let mut o = options(&["-c2", "-i.01", "-p", "a5", "-n"], false).unwrap();
        o.host = host.into();
        let ip: IpAddr = host.parse().unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        if std::net::UdpSocket::bind((ip, 0)).is_err() || Socket::open(ip.is_ipv6(), false).is_err()
        {
            eprintln!("no echo socket for {host} here");
            continue;
        }
        start("ping", &o, false, &mut out, &mut err)
            .ok()
            .expect("a run");
        let text = String::from_utf8(out).unwrap();
        let start = format!(
            "PATTERN: 0xa5\nPING {host} ({host}) {sizes}\n64 bytes from {host}: icmp_seq=1 ttl="
        );
        assert!(text.starts_with(&start), "{text}");
        assert!(
            text.contains("\n2 packets transmitted, 2 received, 0% packet loss, time "),
            "{text}"
        );
        assert_eq!(err, b"");

        // The same request with another pattern in the reply.
        o.pattern = None;
        let mut out = Vec::new();
        let sent = Sent::now();
        let kind = if ip.is_ipv6() { 129 } else { 0 };
        let mut run = Run {
            name: "ping",
            o: &o,
            socket: Socket::open(ip.is_ipv6(), false).ok().unwrap(),
            target: resolve(OsStr::new(host), Family::Any).ok().unwrap(),
            identifier: 7,
            schedule: Schedule::new(&o, false),
            progress: Progress {
                sent: 1,
                ..Progress::default()
            },
            requests: vec![
                None,
                Some(Request {
                    sent,
                    number: 1,
                    answered: false,
                }),
            ],
            buffer: [
                &[kind, 0, 0, 0, 0, 7, 0, 1][..],
                &payload(56, None, sent.wall()),
            ]
            .concat(),
            names: None,
            route: Vec::new(),
            out: &mut out,
            err: &mut err,
        };
        run.buffer[8 + 20] ^= 1;
        let sum = bu_inet::echo::checksum(&run.buffer);
        run.buffer[2..4].copy_from_slice(&sum.to_be_bytes());
        let message = Message {
            from: None,
            size: 64,
            hops: Some(64),
            options: Vec::new(),
            time: None,
            trouble: None,
            local: None,
        };
        let from = SocketAddr::new(ip, 0);
        run.reply(&message, from).unwrap();
        run.reply(&message, from).unwrap();
        run.buffer[2] ^= 1;
        run.reply(&message, from).unwrap();
        let corrupted = u64::from(ip.is_ipv4());
        assert_eq!(
            (run.progress.received, run.progress.corrupted),
            (1, corrupted)
        );
        assert_eq!(run.progress.duplicates, 2 - corrupted);
        run.reply(
            &Message {
                size: 40,
                ..message
            },
            from,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert!(
            lines[0].ends_with(" ms") && lines[4].ends_with(" ms (DUP!)"),
            "{text}"
        );
        assert_eq!(lines[1], "wrong data byte #20 should be 0x14 but was 0x15");
        assert!(
            lines[2].starts_with("#16\t10 11 12 13 15 15 16 ") && lines[2].ends_with(" 2e 2f "),
            "{text}"
        );
        assert_eq!(lines[3], "#48\t30 31 32 33 34 35 36 37 ");
        assert_eq!(
            lines[8].ends_with(" (BAD CHECKSUM!)"),
            ip.is_ipv4(),
            "{text}"
        );
        assert!(
            lines[12].starts_with("40 bytes from ") && lines[12].contains(" ttl=64 (truncated)"),
            "{text}"
        );
    }
}
