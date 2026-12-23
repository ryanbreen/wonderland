use crate::{
    config::{matches, Config},
    human,
};
use bu_service::tai::Time;

#[test]
fn patterns_follow_the_manual() {
    // svlogd(8)'s own example. A time that svlogd adds is not part of the message,
    // and the reference selects only the line without one.
    let message = b"tcpsvd: info: pid 1977 from 127.0.0.1";
    let stamped = [b"2005-12-18_09:13:50.97618 ", &message[..]].concat();
    assert!(!matches(b"*pid*", message));
    assert!(matches(b"*: *: pid *", message));
    assert!(!matches(b"*: *: pid *", &stamped));
    for (pattern, text, expected) in [
        ("", "", true),
        ("", "a", false),
        ("*", "", true),
        ("a", "a", true),
        ("a", "ab", false),
        ("+ab", "aaab", true),
        ("+ab", "b", false),
        ("a*b", "axxb", true),
        ("a*b", "ab", true),
        ("a*b", "axbxb", false),
    ] {
        let found = matches(pattern.as_bytes(), text.as_bytes());
        assert_eq!(found, expected, "{pattern:?} {text:?}");
    }
}

#[test]
fn config_lines() {
    let mut bad = Vec::new();
    let text =
        b"# note\n\ns4096\nn5\nN7\nt60\n!gzip -c\nppre \nu127.0.0.1\nsmany\nzzz\n-*\n+a*\ne*b\n";
    let config = Config::parse(text, |line| bad.push(line.to_vec()));
    assert_eq!(bad, [b"smany".to_vec(), b"zzz".to_vec()]);
    assert_eq!((config.size, config.keep, config.age), (4096, 5, 60));
    // N must be below n.
    assert_eq!(config.least, None);
    assert_eq!(config.processor.as_deref(), Some(b"gzip -c".as_slice()));
    assert_eq!(config.prefix, b"pre ");
    assert_eq!(config.udp.unwrap().port(), 514);
    assert!(config.file);
    assert_eq!(config.select(b"abc"), (true, false));
    assert_eq!(config.select(b"ab"), (true, true));
    assert_eq!(config.select(b"b"), (false, true));
}

#[test]
fn utc_times() {
    let at = |seconds, nanos| human(Time::from_unix(seconds, nanos), '_');
    assert_eq!(at(0, 0), "1970-01-01_00:00:00.00000 ");
    assert_eq!(at(951_782_399, 0), "2000-02-28_23:59:59.00000 ");
    assert_eq!(at(951_782_400, 976_181_234), "2000-02-29_00:00:00.97618 ");
    assert_eq!(at(1_798_761_599, 999_999_999), "2026-12-31_23:59:59.99999 ");
}
