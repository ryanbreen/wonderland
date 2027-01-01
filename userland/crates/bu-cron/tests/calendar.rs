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
fn a_copy_is_told_by_the_end_of_its_name() {
    use bu_cron::spool::copy;
    for name in ["", ".hidden", "#a", "a~", "a.rpmnew", "a.dpkg-old", "a.dpkg-bak", "a.dpkg-backup", "a.dpkg-remove"] {
        assert!(copy(name.as_bytes()), "{name}");
    }
    for name in ["site.dpkg-check", "a.dpkg-old.d", "dpkg", "a.b"] {
        assert!(!copy(name.as_bytes()), "{name}");
    }
}
#[test]
fn a_table_of_the_daemon() {
    use bu_cron::valid_for;
    let table = b"5 5 5 5\n~ ~ * * * root one\n~ ~ * * * root two\n-@daily root three\nA='b\n@daily root four";
    let days = |jobs: &[bu_cron::Job]| -> Vec<_> { jobs.iter().map(|job| job.next_after(0, 1440).unwrap()).collect() };
    let mut all = std::collections::BTreeSet::new();
    for seed in (0..50).map(|n| n << 32) {
        let (jobs, faults) = valid_for(table, true, true, seed).unwrap();
        // It reads the table again each minute.
        assert_eq!(days(&jobs), days(&valid_for(table, true, true, seed).unwrap().0));
        assert_eq!(jobs.iter().map(|job| job.quiet()).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(faults.iter().map(|fault| fault.line).collect::<Vec<_>>(), [0, 1, 5]);
        all.extend(days(&jobs));
    }
    assert!(all.len() > 80, "{}", all.len());
    bu_damage::run("tables", 20_000, 1 << 22, &[table.to_vec()], |bytes| {
        for system in [false, true] {
            let Ok((jobs, _)) = valid_for(bytes, system, system, 1) else {
                continue;
            };
            for job in jobs {
                let _ = job.scheduled(&[60, 120]);
                bu_cron::mail::expand(&job.text, &job.env);
            }
        }
    });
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
#[test]
fn a_step_past_the_end_names_no_time() {
    let start = std::time::Instant::now();
    for job in parse(b"55/10 * * * * a\n* * 30 2 * b\n").unwrap_or_default() {
        assert_eq!(job.next_after(0, 60 * 24 * 365).unwrap(), None);
    }
    assert!(start.elapsed().as_secs() < 30);
}
