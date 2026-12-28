use bu_cron::parse;
#[test]
fn clock_changes() {
    let j = parse(b"CRON_TZ=UTC\n30 1 * * * fixed\n30 * * * * hourly\n").unwrap();
    assert!(j[0].scheduled(&[3600, 7200]).unwrap());
    assert!(!j[0].scheduled(&[7100, 3600, 5400]).unwrap());
    assert!(j[1].scheduled(&[7100, 3600, 5400]).unwrap());
    assert!(j[0].scheduled(&[91800, 5400]).unwrap());
}
#[test]
fn calendar_and_environment() {
    let jobs=parse(b"CRON_TZ=UTC\nMAILTO=\"\"\n@reboot echo \xff\n0 0 13 jan tue-thu/2 cat%a%b\\%c\nMAILTO=b\n@daily next\n").unwrap();
    assert!(jobs[0].reboot());
    assert_eq!(jobs[0].command, b"echo \xff");
    assert_eq!(jobs[1].input, b"a\nb%c\n");
    assert_eq!(jobs[1].env.get(b"MAILTO".as_slice()).unwrap(), b"");
    assert!(jobs[1].due(0).unwrap()); // Thursday
    assert!(jobs[1].due(12 * 86400).unwrap()); // 13th
    assert!(!jobs[1].due(86400).unwrap());
    assert_eq!(jobs[2].next_after(1, 1440).unwrap(), Some(86400));
}
#[test]
fn reject_invalid() {
    for row in [
        "*/0 * * * * bad\n",
        "0 1 0 * * bad\n",
        "@daily no-newline",
        "@unknown job\n",
        "1 2 3 4 5\n",
    ] {
        assert!(parse(row.as_bytes()).is_err());
    }
}
#[test]
fn the_search_skips_no_run() {
    // Spring forward, and half an hour back, at the end of a day that does not match.
    // Then forward within an hour, as on the Chatham Islands, and over the end of a day.
    for (zone, start) in [
        ("EST5EDT,M3.2.0,M11.1.0", 1773000000),
        ("XXX-10:30YYY-11,M10.1.0,M4.1.0", 1775300000),
        ("XXX-12:45YYY,M9.5.0/2:45,M4.1.0/3:45", 1790344800),
        ("XXX-8YYY-11,M10.3.0/21,M3.1.0/2", 1792245600),
        ("UTC", 1709100000),
    ] {
        for row in [
            "*/7 * * * *",
            "0 0 * * 1",
            "30 2 * * *",
            "50 3 * * *",
            "59 23 1,8 * 3",
            "0 1 */2 * *",
        ] {
            let table = format!("CRON_TZ={zone}\n{row} job\n");
            let job = &parse(table.as_bytes()).unwrap()[0];
            let mut from = start - start % 60;
            for _ in 0..4 {
                let slow = (1..20000)
                    .map(|n| from + n * 60)
                    .find(|t| job.due(*t).unwrap());
                assert_eq!(
                    job.next_after(from, 19999).unwrap(),
                    slow,
                    "{zone} {row} {from}"
                );
                from = slow.unwrap_or(from + 86400);
            }
        }
    }
}
