use super::*;
#[test]
fn intersect_selectors() {
    let sel = Selection {
        users: vec![85, 90],
        ttys: vec![b"pts/3".to_vec()],
        commands: vec![b"a\xff".to_vec()],
        pids: vec![44],
        ..Default::default()
    };
    assert!(sel.matches(44, b"a\xff", Some(90), "pts/3"));
    assert!(!sel.matches(44, b"a\xff", None, "pts/3"));
    assert!(!sel.matches(44, b"a\xff", Some(85), "pts/30"));
    assert!(!sel.matches(44, b"a\xfe", Some(85), "pts/3"));
}

/// A misread word here would act on processes that nobody chose.
#[test]
fn a_signal_or_a_priority_may_be_any_word() {
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let mut args = words(&["-c", "sleep", "-int", "-9"]);
    assert_eq!(signal(&mut args), Some(2));
    assert_eq!(args, words(&["-c", "sleep", "-9"]));
    let mut args = words(&["-n", "-", "--ns", "x"]);
    assert_eq!(signal(&mut args), None);
    let mut args = words(&["7", "-30", "+x", "-c", "+5", "a"]);
    assert_eq!(priority(&mut args), Some(5));
    assert_eq!(args, words(&["7", "+x", "-c", "a"]));
}

#[test]
fn numbers_out_of_range_are_no_process() {
    assert_eq!(pid(b"44"), Some(44));
    for word in [&b"0"[..], b"-1", b"99999999999"] {
        assert_eq!(pid(word), Some(0));
    }
    assert_eq!(pid(b"4x"), None);
}

/// The rows are those of the original.
#[test]
fn rows_have_the_columns_of_the_original() {
    assert_eq!(
        row("?", b"root", 328, b"skt"),
        b"?        root       328 skt                "
    );
    let long = row("pts/1", b"longusername", 1234567, b"abcdefghijklmno");
    assert_eq!(long, b"pts/1    longusername 1234567 abcdefghijklmno    ");
    let unsafe_name = row("?", b"root", 328, b"a\x1b[2J\rb");
    assert_eq!(unsafe_name, b"?        root       328 a.[2J.b            ");
}
