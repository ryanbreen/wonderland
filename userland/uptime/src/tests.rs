use super::*;
#[test]
fn clock_and_load() {
    let p = Proc::new(concat!(env!("CARGO_MANIFEST_DIR"), "/fixture"));
    assert_eq!(
        report(Some(&p), "pretty", 90061, &Zone::utc(), 0).unwrap(),
        "up 1 day, 1 hour, 1 minute"
    );
    assert_eq!(
        report(Some(&p), "since", 90061, &Zone::utc(), 0).unwrap(),
        "1970-01-01 00:00:00"
    );
    assert_eq!(
        report(Some(&p), "", 90061, &Zone::utc(), 0).unwrap(),
        " 01:01:01 up 1 day,  1:01,  0 users,  load average: 0.15, 1.24, 2.00"
    );
}

#[test]
fn a_count_of_one_has_no_plural() {
    let p = Proc::new(concat!(env!("CARGO_MANIFEST_DIR"), "/fixture"));
    let line = |users| report(Some(&p), "", 90061, &Zone::utc(), users).unwrap();
    assert!(line(1).contains(",  1 user,  "));
    assert!(line(2).contains(",  2 users,  "));
}
