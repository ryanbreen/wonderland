use super::*;
#[test]
fn sort_uses_slab_pages_and_object_counts_independently() {
    let mut caches=parse(b"slabinfo - version: 2.1\nwide 1 8 1024 4 2 : tunables 0 0 0 : slabdata 1 2 0\nsmall\xff 12 16 64 16 1 : tunables 0 0 0 : slabdata 1 1 0\n").unwrap();
    for key in b"aoun" {
        sort(&mut caches, *key);
        assert_eq!(caches[0].name, b"small\xff");
    }
    for key in b"cpsl" {
        sort(&mut caches, *key);
        assert_eq!(caches[0].name, b"wide");
    }
    let mut out = Vec::new();
    report(&caches, 4096, false, &mut out).unwrap();
    assert!(out.windows(8).any(|s| s == b"16K wide"));
    assert!(out.windows(7).any(|s| s == b"13 / 24"));
}
#[test]
fn rejects_truncated_and_incompatible_snapshots() {
    assert!(parse(b"slabinfo - version: 2.1\ncache 1 2 3 4 5\n").is_err());
    assert!(parse(b"slabinfo - version: 1.1\n").is_err());
}
#[test]
fn caches_that_tie_keep_the_order_of_the_file() {
    let rows = b"slabinfo - version: 2.1\nzeta 5 8 64 4 1 : tunables 0 0 0 : slabdata 2 2 0\nalpha 5 8 64 4 1 : tunables 0 0 0 : slabdata 2 2 0\nbeta 9 9 64 4 1 : tunables 0 0 0 : slabdata 3 3 0\n";
    let mut caches = parse(rows).unwrap();
    sort(&mut caches, b'o');
    assert_eq!(caches.iter().map(|c| c.name).collect::<Vec<_>>(), [&b"beta"[..], b"zeta", b"alpha"]);
    sort(&mut caches, b'n');
    assert_eq!(caches[0].name, b"alpha");
}
#[test]
fn the_first_letter_of_a_sort_word_counts() {
    assert_eq!([&b"Cache"[..], b"x", b""].map(sort_key), *b"coo");
}
#[test]
fn the_last_row_of_the_screen_stays_empty() {
    let data = b"1\n2\n3\n4\n5\n\nheading\nfirst\nsecond\nthird\n";
    let lines = frame(data, 10, 5);
    assert_eq!(lines.len(), 9);
    assert_eq!(lines[6], b"\x1b[7mheadi\x1b[m");
    assert_eq!(lines[8], b"secon");
}
#[test]
fn a_delay_is_a_positive_whole_number() {
    assert_eq!(interval(OsStr::new(" 2")), Ok(2));
    assert_eq!(interval(OsStr::new("0")).unwrap_err(), "delay must be positive integer");
    assert_eq!(interval(OsStr::new("1.5")).unwrap_err(), "illegal delay: '1.5'");
}
