use super::*;

/// As GNU coreutils 9.7 reads them.
#[test]
fn sizes_have_units_and_bases() {
    for (text, bytes) in [
        ("1b", 512),
        ("1B", 1024),
        ("3c", 3),
        ("2k", 2048),
        ("1KiB", 1024),
        ("1kD", 1000),
        ("K", 1024),
        (" 1", 1),
        ("+0x1fk", 31 << 10),
        ("010", 8),
        ("0Q", 0),
        ("9223372036854775807", i64::MAX as u64),
    ] {
        assert_eq!(size(text.as_ref()), Ok(bytes), "{text}");
    }
    for text in [
        "", "1w", "1m", "1Ki", "1cB", "1BB", "1 ", "-1", "++1", "0x", "08", "1.5K",
    ] {
        assert_eq!(size(text.as_ref()), Err(""), "{text}");
    }
    for text in ["1Z", "8E", "9223372036854775808", "99999999999999999999"] {
        assert_eq!(size(text.as_ref()), Err(TOO_LARGE), "{text}");
    }
    assert_eq!(iterations("+3".as_ref()), Ok(3));
    assert_eq!(iterations("-1".as_ref()), Err(""));
    assert_eq!(iterations("99999999999999999999".as_ref()), Err(TOO_LARGE));
}
