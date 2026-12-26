use super::{config::Config, run};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
#[path = "../../crates/bu-holds/fixture.rs"]
mod fixture;
use fixture::Fixture;

fn check(p: &bu_proc::Proc, args: &[&[u8]]) -> (u8, Vec<u8>, Vec<u8>) {
    let (mut out, mut err) = (vec![], vec![]);
    let args: Vec<_> = args
        .iter()
        .map(|a| OsStr::from_bytes(a).to_owned())
        .collect();
    let status = run(p, &args, &mut out, &mut err).unwrap_or(1);
    (status, out, err)
}
#[test]
fn extended_totals() {
    let f = Fixture::new("extended");
    let (s, out, _) = check(&f.0, &[b"-xp", b"27", b"28"]);
    assert_eq!(s, 42);
    assert!(out.starts_with(b"27:   worker arg?\n"));
    assert!(out.windows(7).any(|w| w == b"/a b/c?"));
    // procps 4.0.4 pmap -x (bcapture --linux and the range stand-in run in
    // the pinned image) ends its separator line with a space.
    let rule = b"\n---------------- ------- ------- ------- \ntotal kB";
    assert!(out.windows(rule.len()).any(|w| w == rule));
    assert_eq!(
        out.trim_ascii()
            .rsplit(|&b| b == b'\n')
            .next()
            .unwrap()
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>(),
        [b"total".as_slice(), b"kB", b"12", b"8", b"6"]
    );
}
#[test]
fn detail_range_and_device() {
    let f = Fixture::new("range");
    let (s, out, _) = check(&f.0, &[b"-XXk", b"-A", b"2000,3000", b"27"]);
    assert_eq!(s, 0);
    for field in [b"VmFlags".as_slice(), b"rd mr", b"[heap]", b"Pss"] {
        assert!(out.windows(field.len()).any(|w| w == field));
    }
    let (_, out, _) = check(&f.0, &[b"-d", b"27"]);
    let rows: Vec<_> = std::str::from_utf8(&out).unwrap().lines().skip(1).collect();
    assert_eq!(
        rows,
        [
            "Address           Kbytes Mode  Offset           Device    Mapping",
            "0000000000001000       4 r-x-- 0000000000000000 008:00001 c?",
            "0000000000002000       8 rw--- 0000000000001000 000:00000   [ anon ]",
            "mapped: 12K    writeable/private: 8K    shared: 0K",
        ]
    );
    let (_, out, _) = check(&f.0, &[b"-X", b"27"]);
    assert!(out.windows(3).any(|w| w == b"Pss"));
}

#[test]
fn single_address_and_open_range() {
    let f = Fixture::new("address");
    let rows = |range: &[u8]| {
        check(&f.0, &[b"-qA", range, b"27"])
            .1
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
    };
    assert_eq!(rows(b"1fff"), 2);
    assert_eq!(rows(b"1fff,"), 3);
    assert_eq!(rows(b"4000"), 1);
}

#[test]
fn command_cannot_insert_lines() {
    let f = Fixture::new("command");
    std::fs::write(f.0.process(27).join("cmdline"), b"\x1bhi\x07a\nb\0").unwrap();
    let line = check(&f.0, &[b"27"]).1;
    assert!([&b"27:   .hi.a b\n"[..], b"27:   ?hi?a b\n"]
        .iter()
        .any(|own| line.starts_with(own)));
}

#[test]
fn ordered_detail_columns_and_sums() {
    let f = Fixture::new("detail");
    std::fs::write(f.0.process(27).join("cmdline"), b"worker\0").unwrap();
    std::fs::write(f.0.process(27).join("smaps"), b"1000-2000 rw-p 00000000 00:00 0 /one\nSize: 4 kB\nRss: 3 kB\nShared_Clean: 1 kB\nReferenced: 2 kB\nAnonymous: 1 kB\nLocked: 0 kB\nVmFlags: rd wr\n").unwrap();
    for (flag, expected) in [
        (
            b"-X".as_slice(),
            "Size Rss Referenced Anonymous Locked Mapping",
        ),
        (
            b"-XX",
            "Size Rss Shared_Clean Referenced Anonymous Locked VmFlags Mapping",
        ),
    ] {
        let out = String::from_utf8(check(&f.0, &[flag, b"27"]).1).unwrap();
        let rows: Vec<_> = out.lines().collect();
        assert!(rows[1]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .ends_with(expected));
        let end = rows[1].find("Referenced").unwrap() + "Referenced".len();
        assert_eq!(rows[2].as_bytes()[end - 1], b'2');
        assert_eq!(rows[3].as_bytes()[end - 1], b'=');
        assert_eq!(rows[4].as_bytes()[end - 1], b'2');
    }
}

#[test]
fn a_wrong_line_keeps_what_came_before_it() {
    let read = |text: &str| {
        let (config, problem) = Config::parse(text);
        let names = ["Rss", "Pss", "Mapping"];
        let has: Vec<_> = names
            .into_iter()
            .filter(|name| config.has(name.as_bytes()))
            .collect();
        (has.join(" "), config.path, problem.unwrap_or_default())
    };
    let whole = "# a\n [Mapping]\nShowPath\n[Fields Display]\n\tRss # b\n#Pss\nNope\nMapping\n";
    assert_eq!(read(whole), ("Rss Mapping".into(), true, String::new()));
    let (has, _, problem) = read("[Fields Display]\nRss Pss\nPss");
    assert_eq!((&has[..], problem.starts_with("line 2 ")), ("", true));
    let (has, _, problem) = read("[Fields Display]\nPss\n[Other]\nRss");
    assert_eq!((&has[..], problem.starts_with("line 3 ")), ("Pss", true));
    assert!(read("Rss").2.starts_with("line 1 "));
}
