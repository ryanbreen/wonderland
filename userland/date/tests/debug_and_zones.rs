// The expected output is the original's, from ../batteries/numbers-dates/golden/records.
use std::process::Command;

#[test]
fn invalid_calendar_date() {
    let got = Command::new(env!("CARGO_BIN_EXE_date"))
        .current_dir("../batteries/numbers-dates/input")
        .env("LC_ALL", "C.UTF-8")
        .env("TZ", "UTC")
        .args(["--debug", "-d", "2026-02-30", "+%F"])
        .output()
        .unwrap();

    assert_eq!(got.status.code(), Some(1), "{:?}", got.stderr);
    assert_eq!(String::from_utf8(got.stderr).unwrap(),"date: parsed date part: (Y-M-D) 2026-02-30\ndate: input timezone: TZ=\"UTC\" environment value\ndate: warning: using midnight as starting time: 00:00:00\ndate: error: invalid date/time value:\ndate:     user provided time: '(Y-M-D) 2026-02-30 00:00:00'\ndate:        normalized time: '(Y-M-D) 2026-03-02 00:00:00'\ndate:                                       -- --\ndate:      possible reasons:\ndate:        invalid day/month combination;\ndate:        numeric values overflow;\ndate:        missing timezone\ndate: invalid date ‘2026-02-30’\n");
    assert_eq!(String::from_utf8(got.stdout).unwrap(), "");
}

#[test]
fn missing_zone_uses_utc() {
    let run = |zone: &str| {
        Command::new(env!("CARGO_BIN_EXE_date"))
            .env("TZ", "UTC")
            .args([
                "-d",
                &format!("TZ=\"{zone}\" 2026-05-05 09:00"),
                "+%F %R %z",
            ])
            .output()
            .unwrap()
    };
    let unknown = run("No/Such");
    assert!(unknown.status.success());
    assert_eq!(unknown.stdout, run("UTC").stdout);
}

/// What the original says of an empty date, with the day of the run in each place of a day.
#[test]
fn an_empty_date_is_the_start_of_today() {
    let run = |args: &[&str]| {
        let mut date = Command::new(env!("CARGO_BIN_EXE_date"));
        let got = date.env("LC_ALL", "C").env("TZ", "UTC").args(args);
        let got = got.output().unwrap();
        [got.stdout, got.stderr].map(|text| String::from_utf8(text).unwrap())
    };
    let today = || run(&["+%F"])[0].trim().to_owned();
    // Midnight can pass while this runs.
    let (day, [second, said]) = loop {
        let day = today();
        let got = run(&["--debug", "-d", "", "+%s"]);
        if today() == day {
            break (day, got);
        }
    };
    let second = second.trim();
    assert_eq!(run(&["-d", &format!("@{second}"), "+%F %T"])[0], format!("{day} 00:00:00\n"));
    let expected = format!(
        "date: parsed number part: 00:00:00
date: input timezone: TZ=\"UTC\" environment value
date: using specified time as starting value: '00:00:00'
date: using current date as starting value: '(Y-M-D) {day}'
date: starting date/time: '(Y-M-D) {day} 00:00:00'
date: '(Y-M-D) {day} 00:00:00' = {second} epoch-seconds
date: timezone: TZ=\"UTC\" environment value
date: final: {second}.000000000 (epoch-seconds)
date: final: (Y-M-D) {day} 00:00:00 (UTC)
date: final: (Y-M-D) {day} 00:00:00 (UTC+00)
date: output format: '%s'
"
    );
    assert_eq!(said, expected);
}
