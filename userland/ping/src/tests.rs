use super::*;

#[test]
fn send_cadence_and_last_wait_are_independent() {
    let args = ["-4q", "-c2", "-i", "1.25", "-W3", "-s0", "target"].map(OsString::from);
    let o = Options::parse(&args).unwrap();
    assert_eq!(o.size, 0);
    assert!(o.quiet);
    let now = Instant::now();
    assert_eq!(o.deadline(now, 1) - now, Duration::from_millis(1250));
    assert_eq!(o.deadline(now, 2) - now, Duration::from_secs(3));
}

#[test]
fn a_duplicate_is_known_and_does_not_replace_a_newer_send() {
    let mut pending = Pending::default();
    pending.insert(4, 17);
    pending.insert(5, 21);
    assert_eq!(pending.answer(4), Some((17, false)));
    assert_eq!(pending.answer(4), Some((17, true)));
    assert!(!pending.knows(6));
    pending.insert(5 + WINDOW as u16, 33);
    assert_eq!(pending.answer(5), None);
    assert_eq!(pending.answer(5 + WINDOW as u16), Some((33, false)));
}

#[test]
fn the_destination_chooses_the_form_before_the_options_are_checked() {
    let form = |args: &[&str]| {
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        match Form::choose(&args) {
            Ok(Form::Four(..)) => "four".to_owned(),
            Ok(Form::Six) => "six".to_owned(),
            Ok(Form::Version) => "version".to_owned(),
            Err(e) => e.to_str().unwrap().replace(TRY, ""),
        }
    };
    assert_eq!(form(&["-c1", "127.0.0.1"]), "four");
    assert_eq!(form(&["-c1", "::1"]), "six");
    // An option that only the IPv6 form has, and values that only it takes.
    assert_eq!(form(&["-c1", "-w", "2", "::1"]), "six");
    assert_eq!(form(&["::1", "-nW.5"]), "six");
    assert_eq!(form(&["-s65527", "::1"]), "six");
    // The operand of such an option is not the destination.
    assert_eq!(form(&["-I", "::1", "127.0.0.1"]), "invalid option -- 'I'");
    assert_eq!(form(&["-w", "2", "127.0.0.1", "::1"]), "four");
    assert_eq!(form(&["-4", "-w", "2", "::1"]), UNKNOWN);
    assert_eq!(form(&["-w", "2"]), MISSING);
    assert_eq!(form(&["-nV"]), "version");
    // -t names a type here, and a hop limit there.
    assert_eq!(form(&["-t", "64", "::1"]), "six");
}

// The words and the limits of the reference.
#[test]
fn values_that_do_not_fit() {
    for (args, text) in [
        ("-T 256 a", "option value too big: 256"),
        ("-T x a", "invalid value (`x' near `x')"),
        ("--ttl 0 a", "option value too small: 0"),
        ("-w 0 a", "option value too small: 0"),
        ("-l x a", "invalid preload value (x)"),
        ("-p xyz a", "error in pattern near xyz"),
        ("-f -i 1 a", "-f and -i incompatible options"),
        ("-t 13 a", "unsupported packet type: 13"),
        ("-R --ip-timestamp=tso a", "unsupported timestamp type: tso"),
    ] {
        let args: Vec<_> = args.split(' ').map(OsString::from).collect();
        assert_eq!(Options::parse(&args).err().unwrap(), text, "{args:?}");
    }
    let args = ["-T0x10", "-p", "f0123", "-c0", "a", "b"].map(OsString::from);
    let o = Options::parse(&args).unwrap();
    assert_eq!((o.service, o.count, o.hosts.len()), (Some(16), None, 2));
    assert_eq!(o.pattern, [0xf0, 0x12, 3]);
}

#[test]
fn usage_option_is_not_help() {
    assert!(help(&["--help".into()]));
    assert!(help(&["-?".into()]));
    assert!(!help(&["--usage".into()]));
}

#[test]
fn types_and_records() {
    let parse = |args: &str| {
        let args: Vec<_> = args.split(' ').map(OsString::from).collect();
        let o = Options::parse(&args).unwrap();
        (o.kind, o.record)
    };
    assert_eq!(parse("a"), (Kind::Echo, Record::Nothing));
    assert_eq!(parse("-t MASK -R a"), (Kind::Mask, Record::Route));
    let times = (Kind::Timestamp, Record::Times);
    assert_eq!(parse("--address --timestamp --ip-ti=TSonly a"), times);
    let route = (Kind::Echo, Record::Route);
    assert_eq!(parse("--timestamp --echo -R --ip-ti tsaddr a"), route);
    for (record, length) in [(Record::Route, 39), (Record::AddressesAndTimes, 36)] {
        let option = record.option();
        assert_eq!((option[1], option.len() % 4), (length, 0));
    }
}

fn shown(options: &[u8], verbose: bool) -> String {
    let mut out = Vec::new();
    show::options(&mut out, &mut show::Names::new(true), options, verbose).unwrap();
    String::from_utf8(out).unwrap()
}

// The lines of the reference for the same options.
#[test]
fn options_of_a_reply() {
    let route = [1, 7, 11, 12, 192, 0, 2, 9, 198, 51, 100, 7, 0];
    assert_eq!(shown(&route, false), "NOP\nRR: \t192.0.2.9\n\t198.51.100.7\n");
    let times = [68, 12, 13, 0x10, 0, 0, 0, 5, 0x80, 0, 0, 7];
    assert_eq!(
        shown(&times, true),
        "TS:\t5 ms = 0x00000005\n\t<7> ms = 0x80000007\n\t(1 overflowing hosts)\n"
    );
    let both = [68, 20, 13, 1, 192, 0, 2, 9, 0, 0, 0, 77, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(shown(&both, false), "TS:\t192.0.2.9\t77 ms\n\n");
    assert_eq!(shown(&[0x94, 4, 0, 0], false), "unknown option 94\n");
}

#[test]
fn malformed_options_end_the_list() {
    for options in [&[7][..], &[7, 0], &[7, 1, 1], &[7, 40, 4], &[7, 2], &[68, 2], &[68, 3, 255]] {
        assert!(shown(options, true).trim().is_empty(), "{options:?}");
    }
    assert_eq!(shown(&[7, 7, 255, 1, 2, 3, 4], false), "RR: \t1.2.3.4\n");
}

/// The lines that a run with these arguments shows for these messages, and
/// whether it ends there.
fn told(args: &str, messages: Vec<What>) -> (String, bool) {
    let args: Vec<_> = args.split(' ').map(OsString::from).collect();
    let o = Options::parse(&args).unwrap();
    let mut run = Run::new(&o);
    let mut pending = Pending::default();
    pending.insert(3, Sent::now());
    let mut out = Vec::new();
    for what in messages {
        let message = Message {
            from: Ipv4Addr::new(192, 0, 2, 9),
            seq: 3,
            ttl: Some(63),
            time: None,
            options: Vec::new(),
            size: match &what {
                What::Reply(data) => data.len() + 8,
                What::Error { .. } => 36,
            },
            intact: true,
            what,
        };
        run.arrive(&mut out, &message, &mut pending).unwrap();
    }
    run.totals(&mut out, "h".as_ref(), 1).unwrap();
    (String::from_utf8(out).unwrap(), run.complete())
}

// The lines of the reference for the same messages.
#[test]
fn replies_of_each_type() {
    let echo = || What::Reply(vec![0; 8]);
    let (text, complete) = told("-n -s8 -c2 h", vec![echo(), echo()]);
    assert_eq!(
        text,
        "16 bytes from 192.0.2.9: icmp_seq=3 ttl=63\n\
         16 bytes from 192.0.2.9: icmp_seq=3 ttl=63 (DUP!)\n\
         --- h ping statistics ---\n\
         1 packets transmitted, 1 packets received, +1 duplicates, 0% packet loss\n"
    );
    assert!(complete);
    let times = What::Reply([5u32, 7, 4].iter().flat_map(|t| t.to_be_bytes()).collect());
    let (text, complete) = told("--timestamp -vqc2 h", vec![times]);
    assert!(text.starts_with(
        "40 bytes from 192.0.2.9: icmp_seq=3\n\
         icmp_otime = 5\nicmp_rtime = 7\nicmp_ttime = 4\ndifference = -1 ms\n"
    ));
    assert!(!complete);
    let (text, complete) = told("--mask -c2 h", vec![What::Reply(vec![255, 255, 255, 0])]);
    let line = "32 bytes from 192.0.2.9: icmp_seq=3\nicmp_mask = 255.255.255.0\n";
    assert!(text.starts_with(line), "{text}");
    assert!(complete);
}

#[test]
fn an_error_with_the_request_it_quotes() {
    let quote = [
        0x45, 0, 0, 0x60, 0x6a, 0x16, 0x40, 0, 0x3f, 1, 0xe5, 0x4f, 192, 0, 2, 1, 198, 51, 100, 2,
        8, 0, 1, 2, 0xf, 0x23, 0, 3,
    ];
    let error = |kind| What::Error {
        kind,
        code: 0,
        word: [20, 0, 0, 0],
        quote: Some(quote.to_vec()),
    };
    let request = "Vr HL TOS  Len   ID Flg  off TTL Pro  cks      Src\tDst\tData\n \
        4  5  00 0060 6a16   2 0000  3f  01 e54f 192.0.2.1  198.51.100.2 \n\
        ICMP: type 8, code 0, size 76, id 0x0f23, seq 0x0003\n";
    let (text, complete) = told("-nqc1 h", vec![error(12)]);
    let first = "36 bytes from 192.0.2.9: Parameter problem: IP address = 20.0.0.0\n";
    assert!(text.starts_with(&format!("{first}{request}---")), "{text}");
    assert!(complete);
    let (text, _) = told("-nc1 h", vec![error(11)]);
    let first = "36 bytes from 192.0.2.9: Time to live exceeded\n";
    assert!(text.starts_with(&format!("{first}---")), "{text}");
    let (text, _) = told("-nvc1 h", vec![error(11)]);
    let dump = "IP Hdr Dump:\n 4500 0060 6a16 4000 3f01 e54f c000 0201 c633 6402 \n";
    assert!(text.starts_with(&format!("{first}{dump}{request}---")), "{text}");
}
