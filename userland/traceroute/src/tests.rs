use crate::{
    options::{parse, Options, Request},
    packets::{echoed, hops_back, meaning, opening, ports, SEGMENT},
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
    for bad in ["-w-1", "-wx", "-w1,2,3,4", "-q0", "-q11", "-f0", "-m256", "-e"] {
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
fn a_cut_quotation_is_not_read() {
    let own = Ipv4Addr::LOCALHOST.into();
    let segment = opening(own, own, (4444, 80), 7);
    assert_eq!((segment.len(), ports(&segment)), (SEGMENT, Some((4444, 80))));
    assert_eq!(ports(&segment[..3]), None);
    assert_eq!(echoed(&[8, 0, 0, 0, 1, 2, 3], false, false), None);
    assert_eq!((hops_back(64), hops_back(61), hops_back(255)), (1, 4, 1));
}
