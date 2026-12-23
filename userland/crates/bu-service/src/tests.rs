use crate::{account, options, status::*, tai::Time, Stop};
use std::ffi::OsString;

fn words(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn options_stop_at_the_program() {
    let args = words(&["-vP", "-u", "nobody", "-n-5", "prog", "-x"]);
    let parsed = options(&args, b"vP", b"un").unwrap();
    let given: Vec<_> = parsed
        .given
        .iter()
        .map(|(c, v)| (*c, v.and_then(|v| v.to_str())))
        .collect();
    assert_eq!(
        given,
        [
            (b'v', None),
            (b'P', None),
            (b'u', Some("nobody")),
            (b'n', Some("-5"))
        ]
    );
    assert_eq!(parsed.operands, &args[4..]);
    let bad = |list: &[&str]| options(&words(list), b"v", b"u").unwrap_err();
    assert_eq!(bad(&["-vx"]), Stop::Bad(b"illegal option -- x".to_vec()));
    assert_eq!(
        bad(&["-u"]),
        Stop::Bad(b"option requires an argument -- u".to_vec())
    );
}

#[test]
fn numeric_users_never_default_to_root() {
    let identity = account::numeric(b"5:60:7").unwrap();
    assert_eq!(
        (identity.uid, identity.gid, identity.groups),
        (5, 60, vec![60, 7])
    );
    for spec in ["", "5", "5:", ":5", "5:6:", "x:5", "-1:5", "4294967296:5"] {
        assert_eq!(account::numeric(spec.as_bytes()), None, "{spec}");
    }
    assert_eq!(account::server(b"no-such-account").unwrap(), None);
    assert_eq!(account::server(b"no-such-account:0").unwrap(), None);
    let refused = account::Identity::alone(u32::MAX, 5).assume();
    assert_eq!(
        refused.unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn status_record_layout() {
    // Bytes that the runit runsv in the capture image wrote for a service in
    // ./finish that was told to go down.
    let bytes = [
        0x40, 0, 0, 0, 0x6b, 0x2b, 0x3b, 0x8a, 0x0b, 0xa4, 0x1c, 0x34, 0x23, 1, 0, 0, 0, b'd', 0, 2,
    ];
    let status = Status::unpack(&bytes).unwrap();
    assert_eq!(
        (status.pid, status.want, status.state),
        (291, b'd', State::Finish)
    );
    assert_eq!(status.since.label(), "@400000006b2b3b8a0ba41c34");
    assert_eq!(status.pack(), bytes);
    assert_eq!(Status::unpack(&bytes[..18]), None);
}

#[test]
fn age_counts_from_the_unix_clock() {
    let then = Time::from_unix(100, 900_000_000);
    let now = Time::from_unix(102, 100_000_000);
    assert_eq!(then.age(now).as_millis(), 1200);
    assert_eq!(now.age(then).as_millis(), 0);
    assert_eq!(now.unix(), 102);
}
