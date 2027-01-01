use bu_bytes::Charset;
use bu_regex::{Error, Options, Regex};

#[test]
fn invalid_literals_and_backrefs_stop_at_noncharacters() {
    let re = Regex::new_bytes(b"(\xff)\\1.*x", Options::default()).unwrap();
    let text = b"\xff\xff\x80x\xff\xff\xc3\xa9x";
    assert_eq!(
        re.captures_bytes(text).unwrap().unwrap(),
        [Some(4..9), Some(4..5)]
    );
    assert_eq!(re.find_at_bytes(text, 7), Err(Error::Offset));
    let re = Regex::new_bytes(b"\x82", Options::default()).unwrap();
    assert_eq!(re.find_at_bytes(b"\xe2\x82", 1), Ok(Some(1..2)));
    assert!(!re.is_match_bytes(b"\xe2\x82\xac").unwrap());
}

#[test]
fn malformed_bracket_members_only_supply_range_endpoints() {
    let find = |pattern: &[u8]| {
        Regex::new_bytes(pattern, Options::default())
            .unwrap()
            .find_bytes(b"\xe9\xc3\xa9 ")
            .unwrap()
    };
    assert_eq!(find(b"[\x80-\xff]"), Some(1..3));
    assert_eq!(find(b"[\xe9 ]"), Some(3..4));
    assert_eq!(find(b"[^\xa0]"), Some(1..3));
}

#[test]
fn sed_assertions_count_latin1_letters_without_consuming_them() {
    let find = |pattern| {
        Regex::new(
            pattern,
            Options {
                word_edges: bu_regex::WordEdges::Sed,
                ..Options::default()
            },
        )
        .unwrap()
        .find_bytes(b"r\xe9sum\xe9 sum")
        .unwrap()
    };
    assert_eq!(find(r"\<sum\>"), Some(7..10));
    assert_eq!(find(r"\bsum\b"), Some(7..10));
    assert_eq!(find(r"\Bsum\B"), Some(2..5));
    assert_eq!(find(r"\w+"), Some(0..1));
}

#[test]
fn indexed_dot_star_stays_within_each_valid_run() {
    let re = Regex::new("(.*)\n\\1\n", Options::default()).unwrap();
    let mut text = vec![0xe9];
    for i in 0..500 {
        text.extend_from_slice(format!("aaa,bbb,{i:03}\n").as_bytes());
    }
    let start = text.len();
    text.extend_from_slice(b"end\nend\n");
    assert_eq!(re.find_bytes(&text), Ok(Some(start..text.len())));
    assert_eq!(re.find_bytes(b"a\xffb\na\xffb\n"), Ok(None));
}

// As grep in the C locale: a byte outside ASCII is a character in no class.
#[test]
fn each_byte_is_a_character_in_the_c_locale() {
    let find = |pattern: &[u8], text: &[u8], icase| {
        let options = Options {
            charset: Charset::Bytes,
            icase,
            ..Options::default()
        };
        let re = Regex::new_bytes(pattern, options).unwrap();
        re.find_bytes(text).unwrap()
    };
    let text = "aéb".as_bytes();
    for (pattern, expected) in [
        (&b"a.b"[..], None),
        (b"a..b", Some(0..4)),
        (b".$", Some(3..4)),
        (b"\\xa9", None),
        (b"\xa9", Some(2..3)),
        (b"[\x80-\xff]+", Some(1..3)),
        (b"[^a-z]", Some(1..2)),
        (b"[[:alpha:]]{2}|[[:print:]]\xc3", Some(0..2)),
        (b"\\W+", Some(1..3)),
        (b"a\\b", Some(0..1)),
        (b"\\<b", Some(3..4)),
        (b"(.)\\1", None),
    ] {
        assert_eq!(find(pattern, text, false), expected, "{pattern:?}");
    }
    assert_eq!(find(b"\xe9", b"\xc9", true), None);
    assert_eq!(find("é".as_bytes(), "É".as_bytes(), true), None);
    assert_eq!(find(b"AB", b"\xffab", true), Some(1..3));
}

/// Each of them says what the first one says. The time does not grow with the square of their number.
#[test]
fn a_star_of_a_star_is_one() {
    let many = |n: usize| format!("^h.{}t$", "*".repeat(n));
    let start = std::time::Instant::now();
    for n in [1, 2, 20_000] {
        let regex = Regex::new(&many(n), Options::default()).unwrap();
        assert_eq!(regex.is_match("hello t"), Ok(true), "{n}");
        assert_eq!(regex.is_match("hello u"), Ok(false), "{n}");
    }
    assert!(start.elapsed().as_secs() < 5);
}
