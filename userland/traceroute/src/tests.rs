use crate::{
    options::{parse, Options, Request},
    options::{Tcp, SYN},
    extensions,
    packets::{echoed, hops_back, largest_of, meaning, ports, request, request_of, segment, sequence},
    systems::origins,
    trace::Limits,
};
use bu_sys::icmp6::Trouble;
use std::{ffi::OsString, net::Ipv4Addr, time::Duration};

fn options(args: &[&str]) -> Result<Box<Options>, OsString> {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    parse(&args).map(|request| match request {
        Request::Trace(o) => o,
        _ => panic!("not a trace"),
    })
}

#[test]
fn one_wait_leaves_out_what_other_answers_say() {
    let o = options(&["-w1", "host"]).unwrap();
    assert_eq!((o.wait, o.here, o.near), (Duration::from_secs(1), 0., 0.));
    let o = options(&["-w", "0.5/2", "host", "0x40"]).unwrap();
    assert_eq!((o.wait, o.here, o.near), (Duration::from_millis(500), 2., 10.));
    assert_eq!(o.length, Some(64));
    assert_eq!(options(&["--mtu", "-N4", "host"]).unwrap().window, 1);
    assert_eq!(options(&["-D", "--sport=40000", "-N2", "host"]).unwrap().window, 1);
    assert_eq!(options(&["-T", "--sport=40000", "-N2", "host"]).unwrap().window, 2);
    for bad in ["-w-1", "-wx", "-w1,2,3,4", "-q0", "-q11", "-f0", "-m256", "-L", "-l0x100000", "-Mx"] {
        assert!(options(&[bad, "host"]).is_err(), "{bad}");
    }
}

/// A probe that is late waits by the first answer from its hop, or else from a later one, and never
/// less than a moment or more than the longest wait.
#[test]
fn an_answer_shortens_the_wait_of_the_others() {
    let limits = Limits { wait: Duration::from_secs(5), here: 3., near: 10., queries: 3 };
    let ms = |n| Some(Duration::from_millis(n));
    let next = |times: &[Option<Duration>]| limits.next(1, times).as_millis();
    assert_eq!(next(&[None; 6]), 5000);
    assert_eq!(next(&[ms(100), None, ms(50), ms(20), None, None]), 300);
    assert_eq!(next(&[None, None, None, None, ms(20), ms(900)]), 200);
    assert_eq!(next(&[None, None, None, ms(0)]), 10);
    assert_eq!(next(&[None, None, None, ms(900)]), 5000);
}

/// A router may quote no more of a packet than its first 8 bytes (RFC 792), which have no number.
#[test]
fn a_short_quote_tells_a_request_from_the_others() {
    let ends = (Ipv4Addr::new(10, 0, 0, 1).into(), Ipv4Addr::new(10, 0, 9, 9).into());
    let numbers = || (0..90).map(|at| 0x1234_ffd0 + at);
    let find = |quote: &[u8]| request_of(quote, ends, (7000, 33434), numbers(), 5);
    for (at, number) in numbers().enumerate() {
        let packet = request(ends.0, ends.1, (7000, 33434), number, 5);
        assert_eq!((find(&packet[..8]), sequence(&packet[..8], true)), (Some(at), None));
        assert_eq!(sequence(&packet, true), Some(number));
    }
    let other = request(ends.0, ends.1, (7000, 33434), 7, 5);
    assert_eq!((find(&other[..8]), find(&other[..7])), (None, None));
}

#[test]
fn errors_have_their_marks() {
    let error = |kind, code, info| Trouble {
        target: Ipv4Addr::LOCALHOST.into(),
        kind,
        code,
        info,
    };
    for (six, kind, code, info, expected) in [
        (false, 11, 0, 0, (false, "")),
        (false, 3, 3, 0, (true, "")),
        (false, 3, 1, 0, (true, " !H")),
        (false, 3, 4, 1300, (true, " !F-1300")),
        (false, 3, 12, 0, (true, " !<12>")),
        (true, 3, 0, 0, (false, "")),
        (true, 1, 4, 0, (true, "")),
        (true, 1, 1, 0, (true, " !X")),
        (true, 2, 0, 1280, (true, " !F-1280")),
    ] {
        let (end, mark) = meaning(six, &error(kind, code, info));
        assert_eq!((end, mark.as_str()), expected, "{six} {kind} {code}");
    }
}

#[test]
fn the_smallest_network_names_the_origins() {
    let answer = b"route: 10.1.0.0/16\norigin: AS64500\n\nroute: 10.1.1.0/24\norigin: AS64501\n\n\
        route: 10.1.1.0/24\norigin: AS64502 # twice\n\nroute: 10.1.1.0/24\norigin: AS64501\n\n\
        route: 10.9.0.0/30\norigin: AS1\norigin: \x1b[2J\n";
    assert_eq!(origins(answer, Ipv4Addr::new(10, 1, 1, 7).into()), "AS64501/AS64502");
    assert_eq!(origins(answer, Ipv4Addr::new(10, 1, 2, 7).into()), "AS64500");
    assert_eq!(origins(answer, Ipv4Addr::new(10, 2, 2, 7).into()), "*");
}

#[test]
fn the_flags_of_a_segment_follow_the_options() {
    let tcp = |words: &str| options(&["-T", "-O", words, "host"]).map(|o| o.details.tcp);
    let plain = |flags, largest| Tcp { flags, largest, ..Tcp::default() };
    assert_eq!(tcp("fin,psh,urg"), Ok(plain(0x29, None)));
    assert_eq!(tcp("flags=0x102,ack"), Ok(plain(0x12, Some(0))));
    assert_eq!(tcp("ecn,mss=900"), Ok(plain(0xc2, Some(900))));
    assert_eq!(tcp("ack,sack"), Ok(Tcp { sack: true, ..plain(0x10, None) }));
    for bad in ["syn=1", "flags", "mss=70000", "none"] {
        assert!(tcp(bad).is_err(), "{bad}");
    }
    assert!(options(&["-IOraw,dgram", "host"]).is_err());
    assert_eq!(options(&["-P77", "-N9", "host"]).map(|o| (o.details.protocol, o.window)), Ok((77, 1)));
}

/// The objects are those of RFC 4950 and RFC 5837, after a quotation of 128 bytes and of 132.
#[test]
fn extensions_are_read_and_damaged_ones_are_not() {
    let mut data = vec![0x20, 0, 0, 0, 0, 12, 1, 1, 0, 6, 0x4a, 2, 0xff, 0xff, 0xff, 0xff];
    data.extend([0, 28, 2, 0x8f, 0, 0, 0, 9, 0, 1, 0, 0, 192, 0, 2, 7, 8, b'e', b' ', b'%', 27, 0, 0, 0]);
    data.extend([0, 0, 5, 0xdc, 0, 8, 7, 9, 1, 2, 3, 4]);
    let sum = bu_inet::echo::checksum(&data);
    data[2..4].copy_from_slice(&sum.to_be_bytes());
    let expected = " <MPLS:L=100,E=5,S=0,T=2/L=1048575,E=7,S=1,T=255;\
        OUT:9,192.0.2.7,\"e%20%25%1B\",mtu=1500;7/9:01020304>";
    for (size, start) in [(128, 0), (100, 28), (132, 0)] {
        let quote = [vec![64; size], data.clone()].concat();
        assert_eq!(extensions::of(&quote, start).as_deref(), Some(expected));
        let mut damaged = quote.clone();
        damaged[size + 9] ^= 1;
        assert_eq!(extensions::of(&damaged, start), None);
        assert_eq!(extensions::of(&quote[..quote.len() - 4], start), None);
    }
    // Any bytes at all, without a checksum: only the lengths protect the reader.
    let mut seed = 7u32;
    for at in 0..20000 {
        let mut quote = [vec![64; 128], data.clone()].concat();
        quote[130..132].fill(0);
        for _ in 0..3 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let place = 132 + (seed >> 16) as usize % (quote.len() - 132);
            quote[place] = (seed >> 8) as u8;
        }
        extensions::of(&quote[..quote.len() - at % 60], 0);
    }
}

#[test]
fn a_cut_quotation_is_not_read() {
    let own = Ipv4Addr::LOCALHOST.into();
    let tcp = Tcp { flags: SYN, largest: Some(0), sack: true, ..Tcp::default() };
    let segment = segment(own, own, (4444, 80), 7, &tcp);
    assert_eq!((segment.len(), ports(&segment)), (28, Some((4444, 80))));
    assert_eq!((largest_of(&segment), largest_of(&segment[..23])), (Some(1460), None));
    assert_eq!(ports(&segment[..3]), None);
    assert_eq!(echoed(&[8, 0, 0, 0, 1, 2, 3], false, false), None);
    assert_eq!((hops_back(64), hops_back(61), hops_back(255)), (1, 4, 1));
}
