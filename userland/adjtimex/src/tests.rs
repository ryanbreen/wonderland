//! Runs against a stand-in clock, because a test must not set the machine's. The expected
//! text is what adjtimex 1.29 of Debian 13 wrote in front of the same kind of stand-in.
//! Where ours differs on purpose, a comment says so.
use super::*;
use bu_sys::klog::RtcTime;
use hwclock::moment::{fields, Moment};
use std::{collections::HashMap, time::Duration};

/// Both clocks go on only in a wait, and a little in each look at the hardware clock.
struct Fake {
    system: f64,
    hardware: f64,
    /// How far each has gone since the start.
    gone: (f64, f64),
    /// The rate of the system clock without its tick and frequency.
    rate: f64,
    kept: Timex,
    zone: &'static str,
    interrupts: bool,
    denied: bool,
    files: HashMap<String, String>,
    calls: Vec<String>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            system: 1_735_787_045.25,
            hardware: 1_735_787_045.75,
            gone: (0.0, 0.0),
            rate: 1.0,
            kept: Timex {
                offset: 11,
                frequency: 65536,
                max_error: 222,
                estimated_error: 333,
                status: Timex::UNSYNCHRONIZED,
                constant: 7,
                precision: 1,
                tolerance: 32_768_000,
                tick: 10000,
                ..Default::default()
            },
            zone: "UTC0",
            interrupts: true,
            denied: false,
            // A machine without the record of its boots gets a line that others do not.
            files: [("/var/log/wtmp".into(), String::new())].into(),
            calls: Vec::new(),
        }
    }
}

impl Fake {
    fn pass(&mut self, seconds: f64) {
        self.gone.0 +=
            seconds * (self.rate + speed(self.kept.tick, self.kept.frequency) / 1_000_000.0);
        self.gone.1 += seconds;
    }
    fn run(&mut self, args: &str, input: &str) -> (Result<(), String>, String) {
        let args: Vec<_> = args.split_whitespace().map(OsString::from).collect();
        let mut out = Vec::new();
        let done = start(&args, self, &mut input.as_bytes(), &mut out);
        let done = done.map_err(|e| e.into_string().unwrap());
        (done, String::from_utf8(out).unwrap())
    }
}

impl Clocks for Fake {
    fn now(&mut self) -> Moment {
        Moment::length(self.system + self.gone.0)
    }
    fn steady(&mut self) -> Moment {
        Moment::length(1000.0 + self.gone.1)
    }
    fn sleep(&mut self, time: Duration) {
        self.pass(time.as_secs_f64());
    }
    fn zone(&self) -> Zone {
        Zone::load(Some(self.zone)).unwrap()
    }
    fn open(&mut self, device: &OsStr) -> io::Result<i32> {
        match device == "/dev/rtc0" {
            true => Ok(3),
            false => Err(io::ErrorKind::NotFound.into()),
        }
    }
    fn read(&mut self) -> io::Result<RtcTime> {
        self.pass(0.001);
        Ok(fields(&Zone::utc(), (self.hardware + self.gone.1) as i64).unwrap())
    }
    fn ticks(&mut self, _: bool) -> io::Result<()> {
        Ok(())
    }
    fn tick(&mut self, limit: Duration) -> io::Result<bool> {
        let wait = if self.interrupts {
            1.0 - (self.hardware + self.gone.1).fract()
        } else {
            limit.as_secs_f64()
        };
        self.pass(wait);
        Ok(self.interrupts)
    }
    fn set_system(&mut self, time: Moment) -> io::Result<()> {
        self.calls.push(format!("set {time}"));
        Ok(())
    }
    fn load(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        let file = self.files.get(path.to_str().unwrap());
        file.map(|text| text.clone().into_bytes())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    // adjtimex asks for none of these.
    fn name(&mut self, _: &OsStr) -> Option<String> {
        unreachable!()
    }
    fn write(&mut self, _: &RtcTime) -> io::Result<()> {
        unreachable!()
    }
    fn voltage(&mut self) -> io::Result<u32> {
        unreachable!()
    }
    fn clear_voltage(&mut self) -> io::Result<()> {
        unreachable!()
    }
    fn parameter(&mut self, _: u64, _: u32) -> io::Result<u64> {
        unreachable!()
    }
    fn set_parameter(&mut self, _: u64, _: u32, _: u64) -> io::Result<()> {
        unreachable!()
    }
    fn set_zone(&mut self, _: i32) -> io::Result<()> {
        unreachable!()
    }
    fn store(&mut self, _: &Path, _: &[u8]) -> Result<(), (&'static str, io::Error)> {
        unreachable!()
    }
}

impl Host for Fake {
    fn adjust(&mut self, t: &mut Timex) -> io::Result<i32> {
        const EPERM: i32 = 1;
        const EINVAL: i32 = 22;
        if t.modes != 0 {
            let Timex {
                modes,
                offset,
                frequency,
                status,
                tick,
                ..
            } = *t;
            self.calls.push(format!(
                "modes {modes:#x} offset {offset} frequency {frequency} status {status} tick {tick}"
            ));
            if self.denied {
                return Err(io::Error::from_raw_os_error(EPERM));
            }
        }
        if t.modes & Timex::TICK != 0 {
            if !(9000..=11000).contains(&t.tick) {
                return Err(io::Error::from_raw_os_error(EINVAL));
            }
            self.kept.tick = t.tick;
        }
        if t.modes & Timex::FREQUENCY != 0 {
            self.kept.frequency = t.frequency;
        }
        *t = Timex {
            modes: t.modes,
            seconds: (self.system + self.gone.0) as i64,
            part: 250_000,
            ..self.kept
        };
        Ok(5)
    }
    fn ask(&mut self, _: &OsStr) -> Result<(f64, f64), String> {
        Ok((4.75, 0.5))
    }
    fn append(&mut self, path: &Path, text: &str) -> io::Result<()> {
        let file = self.files.entry(path.to_str().unwrap().into());
        file.or_default().push_str(text);
        Ok(())
    }
}

#[test]
fn values_are_set_in_one_call_and_shown_only_when_asked() {
    let mut fake = Fake::default();
    // A word that is no number is 0, and so is the start of one that is.
    let set = "-T 3 --freq=-5x -tick 9999 -S 4294967361 -o x";
    assert_eq!(fake.run(set, ""), (Ok(()), String::new()));
    let call = "modes 0x4033 offset 0 frequency -5 status 65 tick 9999";
    assert_eq!(fake.calls, [call]);
    let (done, out) = fake.run("-p", "");
    assert_eq!(done, Ok(()));
    assert_eq!(
        out,
        "         mode: 0
       offset: 11
    frequency: -5
     maxerror: 222
     esterror: 333
       status: 64
time_constant: 7
    precision: 1
    tolerance: 32768000
         tick: 9999
     raw time:  1735787045s 250000us = 1735787045.250000
 return value = 5
"
    );
}

#[test]
fn a_reset_steps_the_clock_only_after_a_change() {
    let mut fake = Fake::default();
    assert_eq!(fake.run("-R", ""), (Ok(()), String::new()));
    assert!(fake.calls.is_empty());
    // An offset of -s and one of -o are one, and the last counts.
    assert_eq!(fake.run("-R -s 7 -o -80", "").0, Ok(()));
    let call = "modes 0x8001 offset -80 frequency 0 status 0 tick 0";
    assert_eq!(fake.calls, [call, "set 1735787045.250000"]);
}

#[test]
fn a_refused_value_is_an_error_and_a_wrong_tick_shows_the_range() {
    let mut fake = Fake::default();
    let (done, out) = fake.run("-t 99999", "");
    // The original looks for the range by setting ticks. Ours computes it.
    assert_eq!(fake.calls.len(), 1);
    assert_eq!(done, Err("adjtimex: Invalid argument".into()));
    assert_eq!(
        out,
        "for this kernel:
   USER_HZ = 100 (nominally 100 ticks per second)
   9000 <= tick <= 11000
   -32768000 <= frequency <= 32768000
"
    );
    fake.denied = true;
    let refused = Err("adjtimex: Operation not permitted".into());
    assert_eq!(fake.run("-R -s 5", ""), (refused, String::new()));
}

const TITLES: &str = "                                      --- current ---   -- suggested --
cmos time     system-cmos  error_ppm   tick      freq    tick      freq
";

#[test]
fn adjust_installs_each_third_suggestion() {
    let mut fake = Fake {
        rate: 1.0003,
        ..Default::default()
    };
    (fake.kept.tick, fake.kept.frequency) = (10002, -300_000);
    let (done, out) = fake.run("-a=6 -u", "");
    assert_eq!(done, Ok(()));
    let rows = "1735787046      -0.499877             10002   -300000
1735787056      -0.494922      495.5  10002   -300000
1735787066      -0.489968      495.4  10002   -300000    9997      2374
1735787076      -0.485014      495.4  10002   -300000    9997       812
1735787086      -0.480060      495.4  10002   -300000    9997      2374
1735787096      -0.480059        0.1   9997      2374    9996   6548161
";
    assert_eq!(out, [TITLES, rows].concat());
    let call = "modes 0x4002 offset 0 frequency 2374 status 0 tick 9997";
    assert_eq!(fake.calls, [call]);
}

#[test]
fn adjust_needs_force_for_more_than_a_percent() {
    let fake = || Fake {
        rate: 1.012,
        ..Default::default()
    };
    let (mut kept, mut forced) = (fake(), fake());
    let (done, _) = kept.run("-a=6 -u", "");
    // The original writes this to standard output.
    let error = "\nERROR: required correction is greater than plus/minus 1 percent \
                 (10000 \nparts per million), quitting (use --force-adjust to override).";
    assert_eq!(done, Err(error.into()));
    assert!(kept.calls.is_empty());
    assert_eq!(forced.run("-a=6 -u --force-adjust", "").0, Ok(()));
    let call = "modes 0x4002 offset 0 frequency 6552698 status 0 tick 9879";
    assert_eq!(forced.calls, [call]);
    // A review needs it too. The original sets the rate of a review whatever it is.
    let log = "2025-01-01 03:04 1735700645.5 0.01 1735700645.250 10000 0 n 1735700645.750 n
2025-01-02 03:04 1735787045.5 0.01 1735787045.250 10000 0 y 1735787045.750 y
";
    let (mut kept, mut forced) = (fake(), fake());
    for fake in [&mut kept, &mut forced] {
        fake.kept.tick = 10200;
        fake.files.insert("log".into(), log.into());
    }
    assert_eq!(kept.run("-a --review=log", "").0, Err(error.into()));
    assert!(kept.calls.is_empty());
    let (done, _) = forced.run("-a --review=log --force-adjust", "");
    assert_eq!(done, Ok(()));
    let call = "modes 0x4002 offset 0 frequency 0 status 0 tick 10000";
    assert_eq!(forced.calls, [call]);
}

#[test]
fn a_comparison_corrects_the_hours_and_the_drift() {
    let mut fake = Fake {
        hardware: 1_735_840_000.0,
        zone: "EST5EDT",
        ..Default::default()
    };
    let drift = "-3.5 1735700645 0.25\n0\nLOCAL\n";
    fake.files.insert("/etc/adjtime".into(), drift.into());
    let (done, out) = fake.run("-c=2", "");
    assert_eq!(done, Ok(()));
    let warnings = "WARNING: CMOS time 1735858001 differs from system time 1735787046 \
                    by -19.00 hours\nWARNING: CMOS time is 42.58 min ahead of system clock\n";
    let rows = "1735789597   -2551.396458             10000     65536
1735789607   -2551.396043       41.5  10000     65536
";
    assert_eq!(out, [warnings, TITLES, rows].concat());
    // Without interrupts it looks until the second changes.
    let mut fake = Fake {
        interrupts: false,
        files: fake.files,
        ..Default::default()
    };
    let rows = "1735787044       2.750124             10000     65536
1735787054       2.750539       41.5  10000     65536
";
    assert_eq!(fake.run("-c=2 -u", "").1, [TITLES, rows].concat());
}

#[test]
fn a_line_of_the_log_asks_what_happened_since_the_last() {
    let mut fake = Fake {
        zone: "EST5EDT",
        ..Default::default()
    };
    let old = "2025-01-01 03:04 1735700640.5 0.01 1735700645.250 9999   65536 n \
               1735700645.750 n\n";
    let drift = "10.0 1735750645 0.0\n1735700645\nUTC\n";
    fake.files.insert("log".into(), old.into());
    fake.files.insert("/etc/adjtime".into(), drift.into());
    // The original takes `soon' for the time of the system clock. Ours asks again.
    let answers = "\nr\n\nsoon\n22:04:10\n0.1\nx\ny\nn\n";
    let (done, out) = fake.run("-w -u -l=log", answers);
    assert_eq!(done, Ok(()));
    let ask = "What time was that according to your reference (EST)?
(hh:mm:ss, or `r' to retry, or `q' to quit): ";
    let press = "Please press <enter> when you know the time of day:   \
                 system time then was Wed Jan  1 22:04:05 2025 EST\n";
    let facts = "      reference time is Wed Jan  1 22:04:10 2025
reference time - system time = 1735787050.000 - 1735787045.250 = 4.750 sec
How big could the error be in this, in seconds?
(or `r' to retry, or `q' to quit) [.5] : Last clock comparison was at Tue Dec 31 22:04:00 2024
Kernel time variables have changed - bad.
System clock is currently not disciplined - good.
Checking wtmp file...
System has not booted since Tue Dec 31 22:04:00 2024 - good.
System time has not been changed since Tue Dec 31 22:04:00 2024 - good.
Checking /etc/adjtime...
/sbin/hwclock set system time and adjusted the cmos clock 
at Wed Jan  1 11:57:25 2025 - bad.
";
    let system = "
Are you sure that, since Tue Dec 31 22:04:00 2024,
  the system clock has run continuously,
  it has not been reset with `date' or `/sbin/hwclock`,
  the kernel time variables have not been changed, and
  the computer has not been suspended? (y/n) [n] ";
    // The original has the digits of the reference's error here, -109.94 +- 1.27.
    let estimate = "The estimated error in system time is -109.9 +- 1.3 ppm\n";
    let cmos = "
Are you sure that, since Tue Dec 31 22:04:00 2024,
  the real time clock (cmos clock) has run continuously,
  it has not been reset with `/sbin/hwclock',
  no operating system other than Linux has been running, and
  ntpd has not been running? (y/n) [n] ";
    let asked = [
        press, ask, press, ask, ask, facts, system, system, estimate, cmos,
    ];
    assert_eq!(out, asked.concat());
    let new = "2025-01-02 03:04 1735787050.00 0.10 1735787045.250 10000   65536 y \
               1735787045.750 n\n";
    assert_eq!(fake.files["log"], [old, new].concat());
    // The end of the input is no answer, and the original asks for ever.
    let (done, _) = fake.run("-l=log -u", "y\n");
    let error = "adjtimex: the input ended before an answer";
    assert_eq!(done, Err(error.into()));
    assert_eq!(fake.files["log"], [old, new].concat());
}

#[test]
fn a_log_with_a_comparison_asks_about_one_more_line() {
    let mut fake = Fake::default();
    let (done, out) = fake.run("-c=3 -u -l=log", "n\n\n");
    assert_eq!(done, Ok(()));
    assert_eq!(out.matches("Are you sure").count(), 2);
    let log = "2025-01-02 03:04 0 0 1735787045.500 10000   65536 n 1735787046.000 n
2025-01-02 03:04 0 0 1735787065.500 10000   65536 y 1735787066.000 y
2025-01-02 03:04 0 0 1735787065.501 10000   65536 n 1735787066.001 y
";
    assert_eq!(fake.files["log"], log);
}

#[test]
fn values_beside_a_log_are_ignored_with_a_warning() {
    let mut fake = Fake::default();
    // The original has no warning.
    let warning = "WARNING: options that set values are ignored with --log, --host, --watch, \
                   and --review\n";
    for args in ["-f 131072 -u -l=log", "-t 10001 --review=log"] {
        let (done, out) = fake.run(args, "n\n");
        assert_eq!((done, out.starts_with(warning)), (Ok(()), true));
    }
    assert!(fake.calls.is_empty());
}

#[test]
fn a_reference_is_in_the_zone_that_the_question_names() {
    // On both sides of the end of summer time in New York, and before its start.
    for (system, answer, time) in [
        (1_762_065_000.25, "01:30:00", "1762065000.0"),
        (1_762_061_400.25, "01:30:00", "1762061400.0"),
        (1_762_063_190.25, "02:00:02", "1762063202.0"),
        (1_762_063_210.25, "00:59:58", "1762063198.0"),
        (1_741_503_590.25, "03:00:05", "1741507205.0"),
    ] {
        let mut fake = Fake {
            system,
            zone: "EST5EDT,M3.2.0,M11.1.0",
            ..Default::default()
        };
        let (done, _) = fake.run("-w -u -l=log", &format!("\n{answer}\n1\nn\n"));
        assert_eq!(done, Ok(()));
        let logged = fake.files["log"].split(' ').nth(2).map(str::to_owned);
        assert_eq!(logged.as_deref(), Some(time));
    }
}

#[test]
fn a_reference_near_midnight_is_of_the_nearest_day() {
    let mut fake = Fake {
        system: 1_735_775_999.5,
        ..Default::default()
    };
    let (done, _) = fake.run("-w -u -l=log", "\n00:00:02\n1\nn\n");
    assert_eq!(done, Ok(()));
    // The original takes the day of the system clock, and is off by a day.
    assert!(fake.files["log"].starts_with("2025-01-02 00:00 1735776002.0 1.0 1735775999.500"));
}

#[test]
fn a_review_estimates_both_clocks_and_adjust_follows_it() {
    let mut fake = Fake {
        zone: "EST5EDT",
        ..Default::default()
    };
    let log = "2025-01-01 03:04 1735700645.5 0.01 1735700645.250 10000   65536 n 1735700645.750 n
not a line of the log
2025-01-02 03:04 1735787045.50 0.10 1735787046.250 10001   65536 y 1735787049.750 y
";
    fake.files.insert("log".into(), log.into());
    let (done, out) = fake.run("-a --review=log", "");
    assert_eq!(done, Ok(()));
    let title = "start                     finish                    days    ";
    let span = "Tue Dec 31 22:04:05 2024  Wed Jan  1 22:04:06 2025  1.0000  ";
    // The original keeps its two estimates, and writes -3.9998 and 5860626. Ours lets the
    // rate between the clocks, which is known well, correct both.
    let expected = format!(
        "{title}sys - cmos (ppm)
{span}-135.7218 +- 0.0002
{title}cmos_error (ppm)
{span}46.3 +- 1.2
{title}sys_error (ppm)
{span}-89.4 +- 1.2
least-squares solution:
   cmos_error = 46.3 +- 1.2 ppm
      suggested adjustment = -3.9999 sec/day
        current adjustment = 0.0000 sec/day
   sys_error = -89.4 +- 1.2 ppm
      suggested tick = 10000  freq =   5860679
        current tick = 10000  freq =     65536
note: clock variations and unstated data errors may mean that the
least squares solution has a bigger error than estimated here
new tick = 10000  freq = 5860679
"
    );
    assert_eq!(out, expected);
    let call = "modes 0x4002 offset 0 frequency 5860679 status 0 tick 10000";
    assert_eq!(fake.calls, [call]);
}

#[test]
fn a_line_that_was_cut_short_costs_only_itself() {
    let path = std::env::temp_dir().join(format!("adjtimex-log-{}", std::process::id()));
    std::fs::write(&path, "whole\ncut sh").unwrap();
    let mut machine = Machine::default();
    for line in ["", "one\n", "two\n"] {
        Host::append(&mut machine, &path, line).unwrap();
    }
    // Another one is about to take its own entry back, because the disk is full.
    use std::os::fd::AsFd;
    let other = std::fs::File::options().append(true).open(&path).unwrap();
    bu_sys::lock_exclusive(other.as_fd()).unwrap();
    let end = other.metadata().unwrap().len();
    std::thread::scope(|scope| {
        let done = scope.spawn(|| Host::append(&mut Machine::default(), &path, "three\n"));
        std::thread::sleep(std::time::Duration::from_millis(200));
        other.set_len(end).unwrap();
        drop(other);
        done.join().unwrap().unwrap();
    });
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(text, "whole\ncut sh\none\ntwo\nthree\n");
}

/// Another one has the lock while a rotation of the logs gives the name to a new file.
#[test]
fn a_log_that_was_replaced_gets_the_entry() {
    use std::{fs, os::fd::AsFd};
    let path = std::env::temp_dir().join(format!("adjtimex-new-{}", std::process::id()));
    let new = path.with_extension("new");
    fs::write(&path, "old\n").unwrap();
    fs::write(&new, "cut sh").unwrap();
    let old = fs::File::open(&path).unwrap();
    bu_sys::lock_exclusive(old.as_fd()).unwrap();
    std::thread::scope(|scope| {
        let done = scope.spawn(|| Host::append(&mut Machine::default(), &path, "entry\n"));
        std::thread::sleep(Duration::from_millis(300));
        fs::rename(&new, &path).unwrap();
        drop(old);
        done.join().unwrap().unwrap();
    });
    let text = fs::read_to_string(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(text, "cut sh\nentry\n");
}

/// A rotation of the logs has taken the log away and not made the new one yet, in a folder
/// where this user can make none. A link leads to the folder of each step, so that each
/// comes at once.
#[test]
fn a_log_that_is_away_during_a_rotation_gets_the_entry() {
    use std::{
        fs,
        os::{
            fd::AsFd,
            unix::fs::{symlink, PermissionsExt},
        },
    };
    if bu_sys::user_ids().1 == 0 {
        // Root can make a file in every folder.
        return;
    }
    let top = std::env::temp_dir().join(format!("adjtimex-away-{}", std::process::id()));
    for (folder, log) in [("a", Some("old\n")), ("b", None), ("c", Some("new\n"))] {
        let folder = top.join(folder);
        fs::create_dir_all(&folder).unwrap();
        if let Some(text) = log {
            fs::write(folder.join("log"), text).unwrap();
        }
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let lead = |to: &str| {
        symlink(to, top.join("next")).unwrap();
        fs::rename(top.join("next"), top.join("now")).unwrap();
    };
    lead("a");
    let path = top.join("now/log");
    let old = fs::File::open(&path).unwrap();
    bu_sys::lock_exclusive(old.as_fd()).unwrap();
    let (waited, done) = std::thread::scope(|scope| {
        let done = scope.spawn(|| Host::append(&mut Machine::default(), &path, "entry\n"));
        std::thread::sleep(Duration::from_millis(300));
        lead("b");
        drop(old);
        std::thread::sleep(Duration::from_millis(300));
        let waited = !done.is_finished();
        lead("c");
        (waited, done.join().unwrap())
    });
    let texts = ["a/log", "c/log"].map(|name| fs::read_to_string(top.join(name)).unwrap());
    for folder in ["a", "b", "c"] {
        fs::set_permissions(top.join(folder), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::remove_dir_all(&top).unwrap();
    done.unwrap();
    assert!(waited);
    assert_eq!(texts, ["old\n", "new\nentry\n"]);
}
