//! Runs against stand-in clocks, because a test must not set the machine's. Each expected
//! text is what hwclock of util-linux 2.41.5 did in front of the same stand-in, less its
//! version line.
use super::*;
use bu_sys::klog::RtcTime;
use std::{cell::RefCell, collections::HashMap};

/// Both clocks run on one count of microseconds, which looking at them moves on.
struct Fake {
    system: i64,
    hardware: i64,
    zone: &'static str,
    name: Option<&'static str>,
    interrupts: bool,
    /// The calls that fail, with the errno.
    fails: Vec<(&'static str, i32)>,
    /// A step of the system clock once it reaches a time, and the sum of those taken.
    step: Option<(i64, i64)>,
    stepped: i64,
    /// The device can be open only once.
    open: bool,
    files: HashMap<String, String>,
    calls: RefCell<Vec<String>>,
}

const START: i64 = 1_735_787_045;

impl Default for Fake {
    fn default() -> Self {
        Self {
            system: START * 1_000_000 + 250_000,
            hardware: START * 1_000_000 + 750_000,
            zone: "EST5EDT",
            name: Some("rtc-pl031"),
            interrupts: true,
            fails: Vec::new(),
            step: None,
            stepped: 0,
            open: false,
            files: HashMap::new(),
            calls: RefCell::default(),
        }
    }
}

impl Fake {
    fn call(&mut self, name: &'static str, text: String) -> io::Result<()> {
        self.calls.borrow_mut().push(text);
        match self.fails.iter().find(|(call, _)| *call == name) {
            Some(&(_, errno)) => Err(io::Error::from_raw_os_error(errno)),
            None => Ok(()),
        }
    }
    fn pass(&mut self, micros: i64) {
        self.system += micros;
        self.hardware += micros;
        if let Some((_, step)) = self.step.take_if(|(at, _)| self.system >= *at) {
            self.system += step;
            self.stepped += step;
        }
    }
    /// The status, both outputs, and the calls that change something.
    fn run(&mut self, args: &str) -> (u8, String, String, Vec<String>) {
        let args: Vec<OsString> = args.split_whitespace().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        self.open = false;
        let (status, written) = hwclock(&args, self, &mut out, &mut err);
        written.unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (status, text(out), text(err), self.calls.take())
    }
}

impl Clocks for Fake {
    fn now(&mut self) -> Moment {
        self.pass(10);
        Moment::new(0, self.system)
    }
    fn steady(&mut self) -> Moment {
        self.pass(10);
        Moment::new(0, self.system - self.stepped)
    }
    fn sleep(&mut self, time: Duration) {
        self.pass(time.as_micros() as i64);
    }
    fn zone(&self) -> Zone {
        Zone::posix(self.zone).unwrap()
    }
    fn open(&mut self, device: &OsStr) -> io::Result<i32> {
        match self.fails.iter().find(|(call, _)| *call == "open") {
            Some(&(_, errno)) => Err(io::Error::from_raw_os_error(errno)),
            None if self.open => Err(io::Error::from_raw_os_error(16)),
            None if device == "/dev/rtc0" => {
                self.open = true;
                Ok(4)
            }
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }
    fn name(&mut self, _: &OsStr) -> Option<String> {
        self.name.map(String::from)
    }
    fn read(&mut self) -> io::Result<RtcTime> {
        self.pass(10);
        match self.fails.iter().find(|(call, _)| *call == "read") {
            Some(&(_, errno)) => Err(io::Error::from_raw_os_error(errno)),
            None => Ok(moment::fields(&Zone::utc(), self.hardware / 1_000_000).unwrap()),
        }
    }
    fn write(&mut self, time: &RtcTime) -> io::Result<()> {
        let at = self.system as f64 / 1e6;
        self.call("write", format!("set {time:?} at {at:.3}"))
    }
    fn ticks(&mut self, _: bool) -> io::Result<()> {
        if self.interrupts {
            return Ok(());
        }
        Err(io::Error::from_raw_os_error(25))
    }
    fn tick(&mut self, limit: Duration) -> io::Result<bool> {
        if self.fails.contains(&("tick", 0)) {
            self.pass(limit.as_micros() as i64);
            return Ok(false);
        }
        self.pass(1_000_000 - self.hardware % 1_000_000);
        Ok(true)
    }
    fn voltage(&mut self) -> io::Result<u32> {
        Ok(0x43)
    }
    fn clear_voltage(&mut self) -> io::Result<()> {
        self.call("clear", "clear".into())
    }
    fn parameter(&mut self, parameter: u64, index: u32) -> io::Result<u64> {
        self.call("get", format!("get {parameter} {index}"))
            .map(|()| 0x1f)
    }
    fn set_parameter(&mut self, parameter: u64, index: u32, value: u64) -> io::Result<()> {
        self.call("put", format!("put {parameter} {index} {value}"))
    }
    fn set_system(&mut self, time: Moment) -> io::Result<()> {
        self.call("system", format!("system {time}"))
    }
    fn set_zone(&mut self, minutes_west: i32) -> io::Result<()> {
        self.call("zone", format!("zone {minutes_west}"))
    }
    fn load(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        let file = self.files.get(path.to_str().unwrap());
        file.map(|text| text.clone().into())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn store(&mut self, path: &Path, data: &[u8]) -> Result<(), (&'static str, io::Error)> {
        let text = String::from_utf8(data.to_vec()).unwrap();
        self.files.insert(path.to_str().unwrap().into(), text);
        Ok(())
    }
}

fn with_file(text: &str) -> Fake {
    let mut fake = Fake {
        zone: "UTC0",
        ..Fake::default()
    };
    fake.files.insert("a".into(), text.into());
    fake
}

const SET_NEXT: &str = "set [6, 4, 3, 2, 0, 125, 4, 1, 0] at 1735787046.000";

#[test]
fn the_clock_is_set_as_a_second_starts() {
    let mut fake = Fake::default();
    let (status, out, err, calls) = fake.run("-w");
    assert_eq!((status, out.as_str(), err.as_str()), (0, "", ""));
    assert_eq!(calls, [SET_NEXT]);
    let data = "0.000000 1735787045 0.000000\n1735787045\nUTC\n";
    assert_eq!(fake.files["/etc/adjtime"], data);

    // The clock of a PC ticks half a second after it is set, as does an unknown one.
    for name in [Some("rtc_cmos"), None] {
        let mut fake = Fake {
            name,
            ..Fake::default()
        };
        assert_eq!(
            fake.run("-w").3,
            ["set [5, 4, 3, 2, 0, 125, 4, 1, 0] at 1735787045.500"]
        );
    }
    let calls = Fake::default().run("-w --delay=0.75 -l --adjfile=b").3;
    assert_eq!(
        calls,
        ["set [5, 4, 22, 1, 0, 125, 3, 0, 0] at 1735787045.750"]
    );

    // A given time is that of the start.
    let calls = Fake::default()
        .run("--set --date=@1735805045 --adjfile=b")
        .3;
    assert_eq!(
        calls,
        ["set [5, 4, 8, 2, 0, 125, 4, 1, 0] at 1735787045.250"]
    );
}

#[test]
fn a_time_missed_or_a_step_back_finds_a_new_one() {
    let (_, out, _, calls) = Fake::default().run("-w -v");
    let explained = "\
Trying to open: /dev/rtc0
Using the rtc interface to the clock.
Assuming hardware clock is kept in UTC time.
RTC type: 'rtc-pl031'
Using delay: 0.000000 seconds
missed it - 1735787045.250020 is too far past 1735787045.000000 (0.250020 > 0.001000)
1735787046.000000 is close enough to 1735787046.000000 (0.000000 < 0.002000)
Set RTC to 1735787046 (1735787045 + 1; refsystime = 1735787045.000000)
Setting Hardware Clock to 03:04:06 = 1735787046 seconds since 1969
ioctl(RTC_SET_TIME) was successful.
Not adjusting drift factor because the --update-drift option was not used.
New /etc/adjtime data:
0.000000 1735787045 0.000000
1735787045
UTC
";
    let (head, rest) = out.split_at(out.find("Trying").unwrap());
    assert!(
        head.ends_with("\nSystem Time: 1735787045.250010\n"),
        "{head}"
    );
    assert_eq!(rest, explained);
    assert_eq!(calls, [SET_NEXT]);

    // An hour back: the next second of the new time, and not of the old one.
    let mut fake = stepping(400_000, -3600);
    fake.name = Some("rtc_cmos");
    let (_, out, _, calls) = fake.run("-w -v");
    assert!(out.contains("time jumped backward -3599.8"), "{out}");
    assert!(
        out.contains("Set RTC to 1735783445 (1735787045 + -3600; refsystime"),
        "{out}"
    );
    assert_eq!(
        calls,
        ["set [5, 4, 2, 2, 0, 125, 4, 1, 0] at 1735783445.500"]
    );
    let data = "0.000000 1735783445 0.000000\n1735783445\nUTC\n";
    assert_eq!(fake.files["/etc/adjtime"], data);
}

/// A step of the system clock by whole seconds, this far into the first second.
fn stepping(micros: i64, seconds: i64) -> Fake {
    Fake {
        zone: "UTC0",
        step: Some((START * 1_000_000 + micros, seconds * 1_000_000)),
        ..Fake::default()
    }
}

#[test]
fn a_step_of_the_system_clock_is_not_time_that_passed() {
    for seconds in [300, -3600] {
        for (args, want) in [
            ("--show", "2025-01-02 03:04:05.7"),
            ("--get", "2025-01-02 03:04:05.7"),
        ] {
            for interrupts in [true, false] {
                let mut fake = stepping(400_000, seconds);
                fake.interrupts = interrupts;
                let (status, out, err, _) = fake.run(args);
                assert_eq!((status, err.as_str()), (0, ""));
                assert!(out.starts_with(want), "{args} {seconds}: {out}");
            }
        }
        // The given time, a second later for the wait.
        let mut fake = stepping(400_000, seconds);
        let calls = fake.run("--set --date=@1735787045 --update-drift").3;
        assert!(calls[0].starts_with("set [6, 4, 3, 2, "), "{calls:?}");

        let mut fake = stepping(400_000, seconds);
        let file = "9.0 1735700646 0.0\n1735700646\nUTC\n";
        fake.files.insert("a".into(), file.into());
        let calls = fake.run("-a --adjfile=a").3;
        assert!(calls[0].starts_with("set [15, 4, 3, 2, "), "{calls:?}");

        // The drift is learned from the time after the step.
        let mut fake = stepping(400_000, seconds);
        fake.hardware += seconds * 1_000_000;
        let file = "0.0 1735600000 0.0\n1735600000\nUTC\n";
        fake.files.insert("a".into(), file.into());
        let out = fake.run("-w --update-drift --adjfile=a -v").1;
        assert!(out.contains("Clock drifted -0.4"), "{seconds}: {out}");
    }
}

#[test]
fn a_drift_without_a_time_corrects_nothing() {
    for file in ["2.0", "2.0 17", "2.0 1735", "2.0 0 0.0\n0\nUTC\n"] {
        let run = |args: &str| with_file(file).run(&format!("{args} --adjfile=a"));
        assert_eq!(
            run("-s").3,
            ["zone 0", "system 1735787046.000000"],
            "{file}"
        );
        assert!(
            run("--get").1.starts_with("2025-01-02 03:04:05.7"),
            "{file}"
        );
        let out = run("--predict --date=@1735787045").1;
        assert_eq!(out, "2025-01-02 03:04:05.000000+00:00\n", "{file}");
        let (_, out, _, calls) = run("-a -v");
        assert_eq!(calls.len(), 0, "{file}");
        assert!(out.contains("last adjustment time is zero"), "{out}");
    }
    // A clock that nobody corrected has all of its drift since the calibration.
    let mut fake = with_file("2.0 0 0.0\n1735700645\nUTC\n");
    fake.hardware -= 2_000_000;
    fake.run("-w --update-drift --adjfile=a");
    let file = &fake.files["a"];
    assert!(file.starts_with("1.5"), "{file}");
}

#[test]
fn a_test_sets_nothing() {
    let file = "9.0 1735700646 0.0\n1735700646\nUTC\n";
    for args in [
        "-w",
        "--set --date=now",
        "-a",
        "-s",
        "--systz",
        "--systz -l",
        "-w --update-drift",
        "--vl-clear",
        "--param-set=1=1",
    ] {
        let mut fake = with_file(file);
        let (status, out, _, calls) = fake.run(&format!("{args} --test --adjfile=a"));
        assert_eq!((status, calls.len()), (0, 0), "{args}");
        let quiet = args.starts_with("--param");
        assert!(
            quiet || out.ends_with("Test mode: nothing was changed.\n"),
            "{args}: {out}"
        );
        assert_eq!(fake.files["a"], file, "{args}");
    }
}

#[test]
fn a_failure_to_set_leaves_the_file() {
    let mut fake = Fake {
        fails: vec![("write", 22)],
        ..Fake::default()
    };
    let (status, _, err, _) = fake.run("-w");
    let text =
        "hwclock: ioctl(RTC_SET_TIME) to /dev/rtc0 to set the time failed: Invalid argument\n";
    assert_eq!((status, err.as_str()), (1, text));
    assert!(fake.files.is_empty());
}

#[test]
fn the_system_clock_follows() {
    let run = |args: &str| Fake::default().run(args).3;
    assert_eq!(
        run("-s"),
        ["zone 0", "zone 300", "system 1735787046.000000"]
    );
    assert_eq!(run("-s -l"), ["zone 300", "system 1735805046.000000"]);
    assert_eq!(run("--systz"), ["zone 0", "zone 300"]);
    assert_eq!(run("--systz -l"), ["zone 300"]);
    let mut fake = with_file("2.0 1735700646 0.0\n1735700646\nUTC\n");
    assert_eq!(
        fake.run("-s --adjfile=a").3,
        ["zone 0", "system 1735787048.000000"]
    );

    // The first failure ends it.
    let mut fake = Fake {
        fails: vec![("zone", 1)],
        ..Fake::default()
    };
    let (status, _, err, calls) = fake.run("-s");
    let text = "hwclock: settimeofday() failed: Operation not permitted\n";
    assert_eq!((status, err.as_str(), calls.len()), (1, text, 1));
}

#[test]
fn a_drift_is_corrected_and_learned() {
    let mut fake = with_file("9.0 1735700646 0.0\n1735700646\nUTC\n");
    let calls = fake.run("-a --adjfile=a").3;
    // 9 seconds a day, one day on: the clock shows 046 when it is 055.
    assert_eq!(
        calls,
        ["set [15, 4, 3, 2, 0, 125, 4, 1, 0] at 1735787045.500"]
    );
    assert_eq!(
        fake.files["a"],
        "9.000000 1735787055 0.000000\n1735700646\nUTC\n"
    );

    let late = |file: &str, clock: i64, args: &str| {
        let mut fake = with_file(file);
        fake.hardware = clock * 1_000_000 + 750_000;
        let out = fake.run(&format!("{args} --update-drift --adjfile=a -v")).1;
        let drift = fake.files["a"].split(' ').next().unwrap().to_owned();
        (drift, out)
    };
    let file = "2000.0 1735700646 0.0\n1735700646\nUTC\n";
    let (drift, out) = late(file, 1_735_788_545, "-w");
    assert!(drift.starts_with("-1535.2"), "{drift}");
    assert!(
        out.contains("in spite of a drift factor of 2000.000000 seconds/day.\n"),
        "{out}"
    );
    let (drift, out) = late(file, 1_735_784_545, "-w");
    assert_eq!(drift, "0.000000");
    assert!(
        out.contains("\nIt is far too much. Resetting to zero.\n"),
        "{out}"
    );
    // A given time is compared with the clock at the start.
    let (drift, _) = late(
        "0 1735700645 0\n1735700645\n",
        1_735_787_044,
        "--set --date=@1735787045",
    );
    assert_eq!(drift, "0.250000");
    let (drift, out) = late("1.5 1735780000 0\n1735780000\n", 1_735_787_040, "-w");
    assert_eq!(drift, "1.500000");
    assert!(out.contains("less than four hours"), "{out}");
}

#[test]
fn an_adjustment_needs_a_reason() {
    let run = |file: &str, args: &str| {
        let mut fake = with_file(file);
        let (status, out, _, calls) = fake.run(&format!("-a --adjfile=a {args}"));
        assert_eq!((status, calls.len()), (0, 0));
        (out, fake.files["a"].clone())
    };
    let small = "Needed adjustment is less than one second, so not setting clock.\n";
    let file = "0.5 1735700646 0.0\n1735700646\nLOCAL\n";
    assert_eq!(run(file, ""), (small.into(), file.into()));
    let changed = "0.500000 1735700646 0.000000\n1735700646\nUTC\n";
    assert_eq!(run(file, "-u"), (small.into(), changed.into()));
    let (out, _) = run("3000 0 0\n0\n", "-v");
    assert!(
        out.contains("because last adjustment time is zero, so history is bad."),
        "{out}"
    );
    let (out, _) = run("3000 1735700646 0\n0\n", "-v");
    assert!(
        out.contains("because drift factor 3000.000000 is far too high."),
        "{out}"
    );
}

#[test]
fn the_clock_is_read_as_a_second_starts() {
    for interrupts in [true, false] {
        let mut fake = Fake {
            interrupts,
            ..Fake::default()
        };
        let (status, out, _, _) = fake.run("--show");
        assert_eq!(status, 0);
        assert!(out.starts_with("2025-01-01 22:04:05.7"), "{out}");
        assert!(out.ends_with("-05:00\n"), "{out}");
    }
    let mut fake = Fake {
        fails: vec![("tick", 0)],
        ..Fake::default()
    };
    let text = "hwclock: select() to /dev/rtc0 to wait for clock tick timed out\n";
    assert_eq!(fake.run("-r"), (1, String::new(), text.into(), Vec::new()));
    let mut fake = Fake {
        fails: vec![("read", 22)],
        ..Fake::default()
    };
    let text =
        "hwclock: ioctl(RTC_RD_NAME) to /dev/rtc0 to read the time failed: Invalid argument\n\
                hwclock: RTC read returned an invalid value.\n";
    assert_eq!(fake.run("-r"), (1, String::new(), text.into(), Vec::new()));
}

#[test]
fn parameters_and_voltages() {
    let (_, out, _, calls) = Fake::default().run("--param-get=bsm --param-index=3");
    assert_eq!(
        (out.as_str(), calls),
        (
            "The RTC parameter 0x2 is set to 0x1f.\n",
            vec!["get 2 3".into()]
        )
    );
    assert_eq!(
        Fake::default().run("--param-set=0x10=010").3,
        ["put 16 0 8"]
    );
    let mut fake = Fake {
        fails: vec![("get", 25)],
        ..Fake::default()
    };
    let text = "hwclock: ioctl(4, RTC_PARAM_GET, param) to /dev/rtc0 failed: Inappropriate ioctl \
                for device\nhwclock: unable to read the RTC parameter 0\n";
    assert_eq!(fake.run("--param-get=0").2, text);
    let (_, out, _, calls) = Fake::default().run("--vl-clear --vl-read");
    let text = "0x01 - Voltage too low, RTC data is invalid\n0x02 - Backup voltage is low\n\
                0x40 - unknown bit(s)\n";
    assert_eq!((out.as_str(), calls), (text, vec!["clear".into()]));
}

#[test]
fn dates_are_read() {
    let zone = Zone::load(Some("EST5EDT,M3.2.0,M11.1.0")).unwrap();
    let at = |text: &str| date::parse(text, &zone, START).map(|t| t - START);
    let midnight = -(22 * 3600 + 4 * 60 + 5);
    let hours = |n: i64| Some(midnight + n * 3600);
    for (text, want) in [
        ("now", Some(0)),
        ("today", hours(0)),
        ("yesterday", hours(-24)),
        ("tomorrow", hours(24)),
        ("@1735787046.9", Some(1)),
        ("@-5", Some(-5 - START)),
        ("+1h +5min", Some(3900)),
        ("+5min3s", Some(303)),
        ("+ 1.5 h", Some(5400)),
        ("-1 day", Some(-86400)),
        (" 1h ago", Some(-3600)),
        ("+1 month", Some(2_629_800)),
        ("+.5h", Some(1800)),
        ("2025- 1- 1T 10:0:0.", hours(10)),
        ("1:2", Some(midnight + 3720)),
        ("10:00:61", Some(midnight + 36061)),
        (" 2025-01-01  10:00:00,5", hours(10)),
        ("25-1-1T10:0:0", hours(10)),
        ("20250101100000", hours(10)),
        ("WED 10:00", hours(10)),
        ("wednesday 2025-01-01", hours(0)),
        ("2025-03-09 02:30", Some(1_741_505_400 - START)),
        ("2025-11-02 01:30", Some(1_762_061_400 - START)),
        ("2025-02-30", Some(1_740_891_600 - START)),
        ("1960-01-01", Some(-315_601_200 - START)),
    ] {
        assert_eq!(at(text), want, "{text}");
    }
    for text in [
        "",
        "NOW",
        "now ",
        " now",
        " +5min",
        "@",
        "@abc",
        "@5x",
        " Wed 10:00",
        "+1.h",
        "+",
        "+0",
        "+5M",
        "+5min 3",
        "+5min -3s",
        "+1h ago",
        "-1h ago",
        "5daysago",
        "10:",
        "10:60",
        "24:00",
        "1:2:3:4",
        "2025-001",
        "2025-00-10",
        "2025-01-32",
        "2025-01-01 ",
        "2025-01-01T10:00",
        "2025-01-01 10:00.5",
        "2025-01-01 10:00Z",
        "2025/01/01",
        "202501011000",
        "20251301100005",
        "12025-01-01",
        "Wed",
        "Thu 10:00",
        "Wed2025-01-01",
        "noon",
        "today 10:00",
        "@99999999999999999999",
    ] {
        assert_eq!(at(text), None, "{text}");
    }
}

#[test]
fn damaged_files_are_read_as_far_as_they_go() {
    let (adj, warnings) = Adj::parse(b" 0x1.8 +12");
    assert_eq!(
        (adj.drift, adj.adjusted, adj.calibrated, adj.scale),
        (1.5, 0, 0, Scale::Unknown)
    );
    let line = "Warning: unrecognized line in adjtime file: ";
    assert_eq!(warnings, [format!("{line} 0x1.8 +12"), line.into()]);
    let (adj, warnings) = Adj::parse(b"-1.5 2 0\n3\nLOCAL");
    assert_eq!(
        (adj.drift, adj.adjusted, adj.calibrated, adj.scale),
        (-1.5, 2, 3, Scale::Unknown)
    );
    assert_eq!(warnings.len(), 1);
}

#[test]
fn help_lists_every_option() {
    assert_eq!(
        bu_opt::unlisted(options::OPTIONS, options::HELP),
        Vec::<String>::new()
    );
}
