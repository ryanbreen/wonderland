use bu_bytes::Charset;
use bu_pcre::{Error, Regex};

#[test]
fn restart_dotall_and_look_behind_by_units() {
    let text = b"a\xff\xc3\xa9x";
    let re = Regex::new("(?s).*(x)").unwrap();
    assert_eq!(
        re.captures_bytes(text).unwrap().unwrap(),
        [Some(2..5), Some(4..5)]
    );
    assert_eq!(re.find_at_bytes(text, 3), Err(Error::InvalidOffset));
    let re = Regex::new_bytes(b"(?<=\xff)(.)").unwrap();
    assert_eq!(
        re.captures_at_bytes(text, 2).unwrap().unwrap(),
        [Some(2..4), Some(2..4)]
    );
    assert!(!re.is_match_bytes(b"\xc3\xbfZ").unwrap());
}

#[test]
fn each_byte_is_a_character_in_the_c_locale() {
    let find = |pattern: &[u8], text: &str| {
        let re = Regex::in_charset(pattern, Charset::Bytes).unwrap();
        re.find_bytes(text.as_bytes()).unwrap()
    };
    assert_eq!(find(b"a..b", "aéb"), Some(0..4));
    assert_eq!(find(br"\xc3", "aéb"), Some(1..2));
    assert_eq!(find(br"[^\x00-\x7f]{2}", "aéb"), Some(1..3));
    assert_eq!(find(br"\w\W\W\w", "aéb"), Some(0..4));
    assert_eq!(find("(?i)É".as_bytes(), "é"), None);
    assert_eq!(find(b"(*UTF)a.b", "aéb"), Some(0..4));
    assert!(Regex::in_charset(br"\x{100}", Charset::Bytes).is_err());
}
