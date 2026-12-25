use super::{
    args::Args,
    source::{sys, Source},
    *,
};
use std::cell::RefCell;

/// Each folder in turn is the system's root for one reading, a second after the last.
struct Steps {
    folders: Vec<PathBuf>,
    at: usize,
    proc: Proc,
}
impl Steps {
    fn new(folders: &[PathBuf]) -> Self {
        Self {
            proc: Proc::new(&folders[0]),
            folders: folders.to_vec(),
            at: 0,
        }
    }
}
impl Source for Steps {
    fn proc(&self) -> &Proc {
        &self.proc
    }
    fn now(&self) -> Result<u64> {
        Ok(1_798_000_000 + self.at as u64)
    }
    fn next(&mut self) -> Result<bool> {
        self.at += 1;
        let next = self.folders.get(self.at);
        next.inspect(|folder| self.proc = Proc::new(folder));
        Ok(next.is_some())
    }
}
/// The three readings of fixture/system.txt, a system with three processors and a source
/// for every report, as folders. A line @N PATH starts a file that the reading N changed.
fn unpack(name: &str) -> (PathBuf, Vec<PathBuf>) {
    let dir = scratch(name);
    let folders: Vec<_> = (0..3).map(|n| dir.join(n.to_string())).collect();
    for part in include_str!("../fixture/system.txt").split("\n@") {
        let (title, text) = part.split_once('\n').unwrap_or((part, ""));
        let (step, title) = title.trim_start_matches('@').split_once(' ').unwrap();
        for folder in &folders[step.parse().unwrap()..] {
            if let Some(path) = title.strip_suffix(" gone") {
                fs::remove_file(folder.join(path)).unwrap();
                continue;
            }
            let (path, link) = title.split_once(" -> ").unwrap_or((title, ""));
            let path = folder.join(path);
            if title.ends_with('/') {
                fs::create_dir_all(path).unwrap();
                continue;
            }
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            if !link.is_empty() {
                std::os::unix::fs::symlink(link, path).unwrap();
                continue;
            }
            let mut text = text.replace("\\0", "\0");
            if !text.is_empty() && !text.ends_with('\0') {
                text.push('\n');
            }
            fs::write(path, text).unwrap();
        }
    }
    (dir, folders)
}
/// What `line` prints for the readings of `folders`.
fn show(line: &str, folders: &[PathBuf]) -> Result<String> {
    let mut words = line.split(' ');
    let name = words.next().unwrap();
    let args: Vec<_> = words.map(OsString::from).collect();
    let mut source = Steps::new(folders);
    let mut w = vec![];
    match name {
        "mpstat" => cpu::report(
            cpu::Options::parse(args)?,
            look::Look::default(),
            &mut source,
            &mut w,
        )?,
        "iostat" => disk::report(
            &disk::Options::parse(args)?,
            &look::Look::default(),
            &mut source,
            &mut w,
        )?,
        "pidstat" => {
            let view = task::View::new(
                task::Options::parse(args)?,
                look::Look::default(),
                source.proc(),
            )?;
            task::report(&view, &mut source, &mut w)?
        }
        "sar" => {
            let o = Args::parse(name, args)?;
            sar::report(&o, sar::Text::new(&o), &mut source, &mut w, |_| Ok(()))?;
        }
        _ => {
            let words = ["-o", "file", "-A", "1", "2"].map(OsString::from).to_vec();
            let o = Args::parse("sar", words)?;
            let records = RefCell::new(vec![]);
            sar::report(&o, sar::Text::new(&o), &mut source, &mut io::sink(), |r| {
                let mut r = r.clone();
                r.fields
                    .insert(b"system".to_vec(), b"Linux\0host\x007.0\0aarch64".to_vec());
                records.borrow_mut().push(r);
                Ok(())
            })?;
            let args: Vec<_> = line.split(' ').skip(1).collect();
            return replay("sadf", &args, &records.into_inner());
        }
    }
    String::from_utf8(w).map_err(|_| invalid())
}
/// A report without its dates and times, and without the lines that name this system. The
/// heading of the USB names is another one in ours: it is in the order of the columns.
fn masked(report: &str) -> Vec<String> {
    let named = [
        " CPU)",
        "sysname",
        "nodename",
        "release",
        "machine",
        "timezone",
        "file-",
        "manufact;product",
    ];
    let mut lines = vec![];
    for line in report
        .lines()
        .filter(|line| !named.iter().any(|name| line.contains(name)))
    {
        let mut text = line.as_bytes().to_vec();
        for shape in ["00:00:00", "0000-00-00", "00/00/00", "1700000000"] {
            for at in 0..text.len().saturating_sub(shape.len() - 1) {
                let place = &mut text[at..at + shape.len()];
                let same = |(a, b): (&u8, u8)| *a == b || b == b'0' && a.is_ascii_digit();
                if place.iter().zip(shape.bytes()).all(same) {
                    place.copy_from_slice(shape.as_bytes());
                }
            }
        }
        lines.push(String::from_utf8(text).unwrap());
    }
    lines
}
/// fixture/reports.txt has what the commands of sysstat 12.7.5 (Debian 13) printed for the
/// same readings, each after a line with ### and the command.
#[test]
fn every_report_is_that_of_the_reference() {
    let (dir, folders) = unpack("system");
    let mut wrong = String::new();
    for part in include_str!("../fixture/reports.txt").split("### ").skip(1) {
        let (line, expected) = part.split_once('\n').unwrap();
        let ours = masked(&show(line, &folders).unwrap());
        let expected = masked(expected);
        let first = (0..ours.len().max(expected.len())).find(|&n| ours.get(n) != expected.get(n));
        if let Some(n) = first {
            wrong += &format!(
                "{line}: line {n}\n{:?}\n{:?}\n",
                ours.get(n),
                expected.get(n)
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
    assert!(wrong.is_empty(), "{wrong}");
}
/// What sysstat 12.7.5 (Debian 13) prints when processor 1 comes on line before the last
/// reading: it has no line and no column yet, and its interrupts are in the sum.
const COMING: &str = "
00:00:00        CPU     %user     %nice   %system   %iowait    %steal     %idle
00:00:00        all     57.71      0.50      8.96      2.49      0.50     29.85
00:00:00          0     20.79      0.99     12.87      4.95      0.99     59.41
00:00:00          2     95.00      0.00      5.00      0.00      0.00      0.00

00:00:00         INTR       all      CPU0      CPU2
00:00:00          sum     86.00     23.00     63.00

00:00:00        CPU     %user     %nice   %system   %iowait    %steal     %idle
00:00:00        all     58.13      0.49      8.87      2.46      0.49     29.56
00:00:00          0     22.33      0.97     12.62      4.85      0.97     58.25
00:00:00          2     95.00      0.00      5.00      0.00      0.00      0.00

00:00:00         INTR       all      CPU0      CPU2
00:00:00          sum   1688.00     23.00     63.00

Average:        CPU     %user     %nice   %system   %iowait    %steal     %idle
Average:        all     57.92      0.50      8.91      2.48      0.50     29.70
Average:          0     21.57      0.98     12.75      4.90      0.98     58.82
Average:          2     95.00      0.00      5.00      0.00      0.00      0.00

Average:         INTR       all      CPU0      CPU2
Average:          sum    887.00     23.00     63.00
";
/// The columns of /proc/interrupts are those of the processors that are on line.
#[test]
fn a_processor_that_is_off_line_does_not_move_the_columns_of_the_others() {
    let (dir, folders) = unpack("offline");
    let line = "mpstat -u -I CPU,SCPU -P 2 1 1";
    let whole = show(line, &folders).unwrap();
    for (at, folder) in folders.iter().enumerate() {
        if at == 2 {
            let ours = show("sar -u -I SUM -P ALL 1 2", &folders).unwrap();
            assert_eq!(masked(&ours).join("\n"), COMING.trim_end());
        }
        for name in ["interrupts", "softirqs"] {
            let path = folder.join("proc").join(name);
            let text = fs::read_to_string(&path).unwrap();
            let without = |row: &str| -> String {
                let label = usize::from(!row.starts_with(' ') || row.contains(':'));
                let words = row.split_whitespace().enumerate();
                let words = words.filter(|(at, _)| *at != label + 1);
                words
                    .map(|(_, word)| format!(" {word}"))
                    .collect::<String>()
                    + "\n"
            };
            fs::write(&path, text.lines().map(without).collect::<String>()).unwrap();
        }
        let path = folder.join("proc/stat");
        let text = fs::read_to_string(&path).unwrap();
        let rows = text.lines().filter(|row| !row.starts_with("cpu1 "));
        fs::write(
            &path,
            rows.map(|row| format!("{row}\n")).collect::<String>(),
        )
        .unwrap();
        fs::write(
            sys(&Proc::new(folder), "devices/system/cpu/online"),
            "0,2\n",
        )
        .unwrap();
    }
    assert_eq!(masked(&show(line, &folders).unwrap()), masked(&whole));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn guest_is_not_counted_twice_and_reset_does_not_wrap() {
    let old = [20, 0, 55, 0, 0, 0, 0, 0, 5, 0];
    let now = [40, 0, 3, 80, 0, 0, 0, 0, 10, 0];
    assert_eq!(cpu(now, old), [15., 0., 0., 0., 0., 0., 0., 5., 0., 80.]);
}
#[test]
fn sector_deltas_and_await() {
    let old = disks(b"8 0 vd\xff 10 0 40 20 10 0 10 20 0 0 0\n").unwrap();
    let now = disks(b"8 0 vd\xff 14 0 60 32 12 0 20 22 0 30 40\n").unwrap();
    let d = delta(now[b"vd\xff".as_slice()], old[b"vd\xff".as_slice()]);
    assert_eq!(rates(&d, 2., 2.), [3., 5., 2.5, 0.]);
    assert_eq!(await_ms(&d, 0), 3.);
}
#[test]
fn history_replays_bytes_and_rejects_torn_tail() {
    let mut bytes = vec![];
    let mut sample = history::Record::new(100);
    sample
        .fields
        .insert(b"stat".to_vec(), b"cpu 1 0 0 3\n".to_vec());
    sample
        .fields
        .insert(b"comment".to_vec(), b"\xff\n".to_vec());
    sample.write(&mut bytes).unwrap();
    let decoded = history::Record::read(&mut &bytes[..]).unwrap().unwrap();
    assert_eq!(decoded.fields, sample.fields);
    bytes.pop();
    assert!(history::Record::read(&mut &bytes[..]).is_err());
}
#[test]
fn replay_reports_the_recording_system() {
    let mut sample = history::Record::new(100);
    assert!(sample.system().is_none());
    sample
        .fields
        .insert(b"system".to_vec(), b"Linux\0h\xff\x006.1\0aarch64".to_vec());
    let mut bytes = vec![];
    sample.write(&mut bytes).unwrap();
    let decoded = history::Record::read(&mut &bytes[..]).unwrap().unwrap();
    assert_eq!(
        decoded.system().unwrap(),
        [&b"Linux"[..], b"h\xff", b"6.1", b"aarch64"].map(<[u8]>::to_vec)
    );
    let mut out = vec![];
    header(&mut out, "", 2, &decoded.system().unwrap()).unwrap();
    assert!(out.starts_with(b"Linux 6.1 (h\xff) \t"));
    sample
        .fields
        .insert(b"system".to_vec(), b"Linux\0h\x006.1".to_vec());
    assert!(sample.system().is_none());
}
/// A private directory for one test's files.
fn scratch(name: &str) -> PathBuf {
    // Tests that run at the same time can ask for the same name.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("bu-activity-{}-{next}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    dir
}
/// The report `name` prints for an activity file holding `records`.
fn replay(name: &str, args: &[&str], records: &[history::Record]) -> Result<String> {
    let (text, result) = replay_with(name, args, records, b"")?;
    result.map(|_| text)
}
/// The same with `rest` after the records, and how the run ended.
fn replay_with(
    name: &str,
    args: &[&str],
    records: &[history::Record],
    rest: &[u8],
) -> Result<(String, Result<u8>)> {
    let dir = scratch(&format!("{name}-{}", args.join("")));
    let path = dir.join("sa01");
    let mut bytes = b"BUSA\x01\0\0\0".to_vec();
    bytes.extend_from_slice(b"19700101\0");
    for r in records {
        r.write(&mut bytes)?;
    }
    bytes.extend(rest);
    fs::write(&path, bytes)?;
    let mut argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    if name == "sadf" {
        argv.insert(1, path.clone().into());
    } else {
        argv.extend([OsString::from("-f"), path.clone().into()]);
    }
    let mut out = vec![];
    let result = report::run(name, &Args::parse(name, argv)?, &mut out);
    fs::remove_dir_all(dir)?;
    Ok((String::from_utf8_lossy(&out).into_owned(), result))
}
/// `one_cpu` with a file more.
fn with(time: u64, source: &str, text: &str) -> history::Record {
    let mut r = one_cpu(time, time * 100);
    r.fields.insert(source.into(), text.into());
    r
}
/// The words of the lines of `text` that start with `start`.
fn rows(text: &str, start: &str) -> Vec<String> {
    let lines = text.lines().filter_map(|line| line.strip_prefix(start));
    lines
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}
#[test]
fn a_counter_that_goes_back_does_not_bring_the_time_since_boot() {
    // iowait goes back alone, and then the processor comes back with new counters.
    let stat = |line: &str| format!("cpu {line}\ncpu0 {line}\n");
    let records = [
        with(10, "stat", &stat("100 0 0 900000 5000")),
        with(11, "stat", &stat("150 0 0 900050 4998")),
        with(12, "stat", &stat("180 0 0 60 10")),
    ];
    let text = replay("sadf", &["-p", "--", "-u"], &records).unwrap();
    let shares = ["%user", "%iowait", "%idle"].map(|name| {
        let lines = text.lines().filter(|line| line.contains(name));
        let last = lines.filter_map(|line| line.rsplit('\t').next());
        last.collect::<Vec<_>>().join(" ")
    });
    assert_eq!(shares, ["50.00 30.00", "0.00 10.00", "50.00 60.00"]);

    // The milliseconds of a disk have 32 bits.
    let disk = |n: u64, ms: u64| format!("8 0 sda {n} 0 {} {ms} 0 0 0 0 0 0 {ms}\n", n * 8);
    let records = [
        with(10, "diskstats", &disk(900_000, (1 << 32) - 40)),
        with(11, "diskstats", &disk(900_010, 60)),
        // Another disk took its place.
        with(12, "diskstats", &disk(5, 20)),
    ];
    let text = replay("sadf", &["-d", "--", "-d"], &records).unwrap();
    assert_eq!(
        rows(&text, "h;1;1970-01-01 "),
        [
            "00:00:11 UTC;sda;10.00;40.00;0.00;0.00;4.00;0.10;10.00;0.00",
            "00:00:12 UTC;sda;5.00;20.00;0.00;0.00;4.00;0.02;4.00;0.00"
        ],
        "{text}"
    );
    // So do the bytes of some interfaces.
    let net = |bytes: u64, packets: u64| format!("eth0: {bytes} {packets}{}\n", " 0".repeat(14));
    let records = [
        with(10, "net/dev", &net((1 << 32) - 1024, 700_000)),
        with(11, "net/dev", &net(1024, 700_002)),
    ];
    let text = replay("sar", &["-n", "DEV"], &records).unwrap();
    assert!(
        text.contains(" eth0      2.00      0.00      2.00      0.00 "),
        "{text}"
    );
}
#[test]
fn a_file_that_the_first_sample_lacks_gives_no_rate() {
    let records = [
        one_cpu(10, 1000),
        with(11, "vmstat", "pgpgin 500000\npgfault 900000\n"),
        with(12, "vmstat", "pgpgin 500007\npgfault 900003\n"),
    ];
    let text = replay("sadf", &["-d", "--", "-B"], &records).unwrap();
    let lines: Vec<_> = text.lines().skip(1).collect();
    assert!(lines[0].ends_with(" UTC;;;;;;;;;;"), "{text}");
    assert!(lines[1].contains(" UTC;7.00;;3.00;"), "{text}");
}
#[test]
fn a_file_that_starts_with_a_comment_names_the_system_that_wrote_it() {
    // As older versions wrote it, without the system.
    let mut first = history::Record::new(5);
    let comment = b"a \"b\" \x1b[2J \xff".to_vec();
    first.fields.insert(b"comment".to_vec(), comment);
    let records = [
        first,
        one_cpu(10, 1000),
        one_cpu(11, 1100),
        restart(20, b"1"),
    ];
    let text = replay("sadf", &["-j", "-C"], &records).unwrap();
    assert!(text.contains("\"nodename\": \"h\""), "{text}");
    assert!(text.contains("\"number-of-cpus\": 1"), "{text}");
    assert!(
        text.contains("\"com\": \"a \\\"b\\\" \\u001b[2J \u{fffd}\""),
        "{text}"
    );
    let text = replay("sadf", &["-p", "-C"], &records).unwrap();
    // One command must not reach the terminal, and other bytes stay.
    assert!(
        text.starts_with("h\t-1\t1970-01-01 00:00:05 UTC\tCOM a \"b\" ?[2J \u{fffd}\n"),
        "{text}"
    );
    let text = replay("sadf", &["-J", "-C"], &records).unwrap();
    let events: Vec<_> = text
        .lines()
        .filter(|line| line.contains("\"event\""))
        .collect();
    let start = "{\"timestamp\":\"1970-01-01 00:00:";
    assert_eq!(
        events,
        [
            format!(
                "{start}05\",\"type\":\"event\",\"name\":\"a \\\"b\\\" \\u001b[2J \u{fffd}\"}}"
            ),
            format!("{start}20\",\"type\":\"event\",\"name\":\"LINUX RESTART\"}}"),
        ]
    );
    assert!(replay("sadf", &["-J", "-H"], &records).is_err());
}
#[test]
fn the_times_of_s_and_e_are_those_that_the_report_shows() {
    let records = [0, 1, 2, 3].map(|hour| with(hour * 3600 + 1, "offset", "7200"));
    let shown = |args: &[&str]| {
        let text = replay("sadf", &[&["-j"], args].concat(), &records).unwrap();
        text.matches("\"interval\"").count()
    };
    assert_eq!(shown(&["-s", "03:00"]), 0);
    assert_eq!(shown(&["-t", "-s", "03:00"]), 2);
    assert_eq!(shown(&["-t", "-e", "03:30"]), 1);
}
#[test]
fn a_damaged_file_shows_what_comes_before_the_damage() {
    let mut torn = vec![];
    one_cpu(12, 1200).write(&mut torn).unwrap();
    torn.pop();
    let good = [one_cpu(10, 1000), one_cpu(11, 1100)];
    for (name, args) in [("sar", ["-u"]), ("sadf", ["-p"]), ("sadf", ["-j"])] {
        let whole = replay(name, &args, &good).unwrap();
        let (text, result) = replay_with(name, &args, &good, &torn).unwrap();
        assert_eq!(text, whole, "{name}");
        assert!(result.is_err(), "{name}");
    }
    // A name for each place of a table that is nearly all places, from a small file.
    let head: String = (0..2000).map(|n| format!(" CPU{n}")).collect();
    let table = format!("{head}\n{}", "1: 1\n".repeat(2000));
    let records = [
        with(10, "interrupts", &table),
        with(11, "interrupts", &table),
    ];
    assert!(replay("sar", &["-I"], &records).is_err());
}
#[test]
fn the_summary_keeps_items_and_columns_apart() {
    // Two devices on one bus, and two that are alike.
    let usb = "1\t0951\t1666\t100\tA\tStick\n1\t046d\tc077\t98\tB\tMouse\n\
               1\t046d\tc077\t98\tB\tMouse\n";
    let records = [10, 11, 12].map(|time| with(time, "usb", usb));
    let text = replay("sar", &["-m", "USB"], &records).unwrap();
    assert_eq!(
        rows(&text, "Summary:"),
        [
            "1 951 1666 100 A Stick",
            "1 46d c077 98 B Mouse",
            "1 46d c077 98 B Mouse"
        ],
        "{text}"
    );
    // The columns move when processor 0 goes off line.
    let records = [
        with(10, "interrupts", "  CPU0 CPU1\n 5: 100 1000\n"),
        with(11, "interrupts", "  CPU0 CPU1\n 5: 110 1500\n"),
        with(12, "interrupts", "  CPU1\n 5: 2100\n"),
        with(13, "interrupts", "  CPU1\n 5: 2800\n"),
    ];
    let text = replay("sar", &["-x", "-I", "ALL", "-P", "ALL"], &records).unwrap();
    let extremes = ["Minimum:", "Maximum:"].map(|name| rows(&text, name).join("|"));
    assert_eq!(
        extremes,
        [
            "sum 490.00 500.00|5 490.00 500.00",
            "sum 700.00 700.00|5 700.00 700.00"
        ],
        "{text}"
    );
}
#[test]
fn mpstat_reports_everything_where_there_is_no_table_of_interrupts() {
    let (dir, folders) = unpack("tables");
    for empty in [true, false] {
        for file in ["interrupts", "softirqs"] {
            for folder in &folders {
                let path = folder.join("proc").join(file);
                if empty {
                    fs::write(path, "").unwrap();
                } else {
                    fs::remove_file(path).unwrap();
                }
            }
        }
        let text = show("mpstat -A 1 1", &folders).unwrap();
        assert!(text.contains("intr/s\n"), "{text}");
        assert!(show("mpstat -I SUM -P ALL 1 1", &folders).is_err());
    }
    fs::remove_dir_all(dir).unwrap();
}
fn system(r: &mut history::Record) {
    r.fields
        .insert(b"system".to_vec(), b"Linux\0h\x006.1\0aarch64".to_vec());
}
/// A sample of a 1-CPU system that has run `ticks` ticks.
fn one_cpu(time: u64, ticks: u64) -> history::Record {
    let mut r = history::Record::new(time);
    system(&mut r);
    let stat = format!("cpu 0 0 0 {ticks}\ncpu0 0 0 0 {ticks}\n");
    r.fields.insert(b"stat".to_vec(), stat.into_bytes());
    r.fields
        .insert(b"uptime".to_vec(), format!("{time} 0\n").into_bytes());
    r
}
/// A restart written by sadc: the recording system and its CPU count.
fn restart(time: u64, cpus: &[u8]) -> history::Record {
    let mut r = history::Record::new(time);
    system(&mut r);
    r.fields.insert(b"cpus".to_vec(), cpus.to_vec());
    r
}
#[test]
fn restart_reports_its_own_cpu_count() {
    // The reference prints a restart's own CPU count, whether or not a
    // sample follows it, and for a file that holds only the restart.
    let last = [one_cpu(10, 100), one_cpu(20, 200), restart(35, b"4")];
    let text = replay("sar", &["-u"], &last).unwrap();
    assert!(text.contains("LINUX RESTART\t(4 CPU)\n"), "{text}");
    let only = replay("sar", &["-u"], &[restart(35, b"4")]).unwrap();
    assert!(only.starts_with("Linux 6.1 (h) \t"), "{only}");
    assert!(only.contains("_aarch64_\t(4 CPU)\n\n"), "{only}");
    assert!(only.ends_with("     LINUX RESTART\t(4 CPU)\n"), "{only}");
    assert_eq!(
        replay("sadf", &["-p", "--", "-u"], &[restart(35, b"4")]).unwrap(),
        "h\t-1\t1970-01-01 00:00:35 UTC\tLINUX-RESTART\t(4 CPU)\n"
    );
    // Restarts written before they carried a count name no count, rather
    // than one with no counters behind it.
    let legacy = [one_cpu(10, 100), history::Record::new(35)];
    let text = replay("sar", &["-u"], &legacy).unwrap();
    assert!(text.ends_with("     LINUX RESTART\n"), "{text}");
    let text = replay("sar", &["-u"], &[history::Record::new(35)]).unwrap();
    assert!(!text.contains("CPU)"), "{text}");
    assert!(text.ends_with("     LINUX RESTART\n"), "{text}");
}
/// The devices of a diskstats file, 1000 s after boot, against what sysstat 12.7.5
/// (Debian 13) prints for the same file and uptime.
#[test]
fn iostat_reports_match_the_reference() {
    const STATS: &[u8] = b"8 0 vda 123456789 2345 9876543210 345678 9876543 87654 8765432100 456789 3 567890 1234567 1234 56 7890123456 789 4321 987
253 0 ram0 3000 0 60000 10 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
    let rows = |args: &[&str]| disk::sample(args, STATS, 1000.).unwrap();
    for (args, expected) in [
        (
            vec!["-d"],
            "Device             tps    kB_read/s    kB_wrtn/s    kB_dscd/s    kB_read    kB_wrtn    kB_dscd
vda           133334.57   4938271.61   4382716.05   3945061.73 4938271605 4382716050 3945061728
ram0              3.00        30.00         0.00         0.00      30000          0          0\n",
        ),
        (
            vec!["-ds"],
            "Device             tps    kB_read/s     kB_w+d/s    kB_read     kB_w+d
vda           133334.57   4938271.61   8327777.78 4938271605 8327777778
ram0              3.00        30.00         0.00      30000          0\n",
        ),
        (
            vec!["-dsx"],
            "Device             tps      kB/s    rqm/s   await  areq-sz  aqu-sz  %util
vda           133334.57 13266049.38    90.05    0.01    99.49    1.23  56.79
ram0              3.00     30.00     0.00    0.00    10.00    0.00   0.00\n",
        ),
        (
            vec!["-dx"],
            "Device            r/s     rkB/s   rrqm/s  %rrqm r_await rareq-sz     w/s     wkB/s   wrqm/s  %wrqm w_await wareq-sz     d/s     dkB/s   drqm/s  %drqm d_await dareq-sz     f/s f_await  aqu-sz  %util
vda           123456.79 4938271.61     2.34   0.00    0.00    40.00 9876.54 4382716.05    87.65   0.88    0.05   443.75    1.23 3945061.73     0.06   4.34    0.64 3196970.61    4.32    0.23    1.23  56.79
ram0             3.00     30.00     0.00   0.00    0.00    10.00    0.00      0.00     0.00   0.00    0.00     0.00    0.00      0.00     0.00   0.00    0.00     0.00    0.00    0.00    0.00   0.00\n",
        ),
        (
            vec!["-dh"],
            "      tps    kB_read/s    kB_wrtn/s    kB_dscd/s    kB_read    kB_wrtn    kB_dscd Device
 133334.57         4.7G         4.2G         3.8G       4.6T       4.1T       3.7T vda
     3.00        30.0k         0.0k         0.0k      29.3M       0.0k       0.0k ram0\n",
        ),
    ] {
        assert_eq!(rows(&args), format!("\n{expected}\n"), "{args:?}");
    }
    let names = |args: &[&str]| {
        let report = rows(args);
        let names = report
            .lines()
            .skip(2)
            .filter_map(|line| line.split(' ').next());
        names.collect::<Vec<_>>().join(" ").trim_end().to_owned()
    };
    assert_eq!(names(&["-d", "-p", "ALL"]), "vda ram0");
    assert_eq!(names(&["-d", "-p", "ALL", "ram0"]), "ram0 vda");
    assert_eq!(names(&["-d", "-p", "ram0", "-p", "ALL"]), "ram0 vda");
    assert_eq!(names(&["-d", "ram0", "vda"]), "vda ram0");
    let split = rows(&["-dxh"]);
    assert_eq!(split.matches("Device").count(), 4);
    assert!(split.contains("    1.23      3.8G     0.06   4.3%    0.64     3.0G vda\n"));
    let json = rows(&["-dx", "-o", "JSON"]);
    let first = "{\"disk_device\": \"vda\", \"r/s\": 123456.79, \"w/s\": 9876.54, \"d/s\": 1.23, \"f/s\": 4.32, \"rkB/s\": 4938271.61, ";
    assert!(json.contains(first), "{json}");
    assert!(
        json.contains("\"f_await\": 0.23, \"rareq-sz\": 40.00, "),
        "{json}"
    );
    // A group's busy share is the mean of its devices'.
    let group = rows(&["-dx", "-g", "all"]);
    assert!(group.contains("\n all "), "{group}");
    assert!(group.trim_end().ends_with(" 28.39"), "{group}");
}
#[test]
fn summary_reports_errors_other_than_a_missing_file() {
    let dir = scratch("sa2");
    fs::write(dir.join("plain"), b"").unwrap();
    let missing = dir.join("absent/sa01");
    let unreadable = dir.join("plain/sa01");
    let run = |path: &Path| {
        let argv = vec![OsString::from("-f"), path.into()];
        report::run("sa2", &Args::parse("sa2", argv).unwrap(), &mut vec![])
    };
    assert!(run(&missing).is_ok());
    assert!(run(&unreadable).is_err());
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn a_partition_is_found_by_its_own_name() {
    let dir = scratch("block");
    for name in ["vda/vda1", "vda/vda2", "vda/queue", "vdb"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    for name in ["vda", "vda/vda1", "vda/vda2", "vdb"] {
        let stat = "1 0 8 1 1 0 8 1 0 1 1\n";
        fs::write(dir.join(name).join("stat"), stat).unwrap();
    }
    let names = |words: &[&str]| {
        let words = words.iter().map(OsString::from).collect();
        let options = disk::Options::parse(words).unwrap();
        let mut names: Vec<_> = disk::block_devices(&dir, &options)
            .unwrap()
            .into_iter()
            .map(|(name, _)| String::from_utf8(name).unwrap())
            .collect();
        names.sort();
        names.join(" ")
    };
    assert_eq!(names(&["-d", "vda1"]), "vda vda1 vdb");
    assert_eq!(names(&["-d", "-p", "vda"]), "vda vda1 vda2 vdb");
    assert_eq!(names(&["-d", "vda"]), "vda vdb");
    fs::remove_dir_all(dir).unwrap();
}
/// Processors, devices, and interfaces stand in the order that the kernel lists
/// them, where names sorted as text would put cpu10 before cpu2.
#[test]
fn rows_keep_the_order_of_the_kernel() {
    let sample = |time: u64| {
        let mut r = history::Record::new(time);
        system(&mut r);
        let stat = ["", "0", "1", "2", "10"].map(|n| format!("cpu{n} 0 0 0 {time}\n"));
        let disks = [("sdb", 16), ("sda", 0), ("sda1", 1)]
            .map(|(name, minor)| format!("8 {minor} {name} {time} 0 8 0 0 0 0 0 0 0 0\n"));
        let net = ["lo", "eth10", "eth2"].map(|n| format!("{n}: {}\n", vec!["1"; 16].join(" ")));
        r.fields.insert(b"stat".to_vec(), stat.concat().into());
        r.fields
            .insert(b"diskstats".to_vec(), disks.concat().into());
        r.fields.insert(b"net/dev".to_vec(), net.concat().into());
        r.fields
            .insert(b"uptime".to_vec(), format!("{time} 0\n").into());
        r
    };
    let labels = |args: &[&str]| -> Vec<String> {
        let text = replay("sar", args, &[sample(10), sample(20)]).unwrap();
        text.lines()
            .filter_map(|line| line.strip_prefix("Average:"))
            .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
            .collect()
    };
    assert_eq!(labels(&["-u", "-P", "ALL"]), ["all", "0", "1", "2", "10"]);
    assert_eq!(labels(&["-d"]), ["sdb", "sda", "sda1"]);
    assert_eq!(labels(&["-n", "DEV"]), ["lo", "eth10", "eth2"]);
    // The totals count each disk once, not its partition again.
    assert_eq!(labels(&["-b"]), ["2.00"]);
}
/// A partition's name is that of a listed disk and a number, with a p between them
/// where the disk's name ends in a digit.
#[test]
fn partitions_are_told_from_disks_by_the_names_around_them() {
    let sample = |time: u64, names: &[&str], physical: Option<&str>| {
        let mut r = one_cpu(time, time);
        let row = |name: &&str| format!("8 0 {name} {time} 0 8 0 0 0 0 0 0 0 0\n");
        let disks: String = names.iter().map(row).collect();
        r.fields.insert(b"diskstats".to_vec(), disks.into());
        if let Some(list) = physical {
            r.fields.insert(b"physical".to_vec(), list.into());
        }
        r
    };
    let total = |names: &[&str], physical| {
        let records = [10, 20].map(|time| sample(time, names, physical));
        let text = replay("sar", &["-b"], &records).unwrap();
        let last = text.lines().last().unwrap();
        last.split_whitespace().nth(1).unwrap().to_owned()
    };
    // Each pair is one disk, and one transfer a second.
    for names in [
        ["sda", "sda1"],
        ["sdp", "sdp12"],
        ["dasda", "dasda1"],
        ["md127", "md127p1"],
        ["nbd0", "nbd0p1"],
        ["loop7", "loop7p1"],
        ["nvme0n1", "nvme0n1p2"],
        ["mmcblk0", "mmcblk0p1"],
        ["zd16", "zd16p3"],
        ["cciss/c0d0", "cciss/c0d0p1"],
    ] {
        assert_eq!(total(&names, None), "1.00", "{names:?}");
    }
    // These are whole, though a number is all that sets them apart.
    for names in [
        ["dm-1", "dm-12"],
        ["loop1", "loop10"],
        ["mmcblk0", "mmcblk0boot0"],
        ["xvda1", "xvda2"],
    ] {
        assert_eq!(total(&names, None), "2.00", "{names:?}");
    }
    // An array's transfers are those of its disks, so only hardware is counted.
    let array = ["sda", "sda1", "sdb", "sdb1", "md0", "dm-0"];
    assert_eq!(total(&array, Some("sda\nsdb\n")), "2.00");
}
/// A process whose threads or memory went down is in the report, and a long name or number
/// stays apart from the time before it, as in sysstat 12.7.5.
#[test]
fn pidstat_reports_a_process_that_shrinks_and_keeps_columns_apart() {
    let dir = scratch("pidstat");
    let folders = ["0", "1"].map(|name| dir.join(name));
    let rows = |args: &str, uid: u32| {
        for (folder, threads) in folders.iter().zip([8, 4]) {
            let process = folder.join("proc/42");
            fs::create_dir_all(folder.join("etc")).unwrap();
            fs::create_dir_all(process.join("fd")).unwrap();
            let size = threads * 1024 * 1024;
            let stat =
                format!("42 (pool) S 1 1 1 0 -1 0 7 0 0 0 5 5 0 0 20 0 {threads} 0 9 {size} 9");
            fs::write(process.join("stat"), stat + &" 0".repeat(28)).unwrap();
            fs::write(process.join("status"), format!("Uid:\t{uid}\t{uid}\n")).unwrap();
            let passwd = "systemd-network:x:998:998::/:/bin/sh\nroot:x:0:0::/:/bin/sh\n";
            fs::write(folder.join("etc/passwd"), passwd).unwrap();
            fs::write(folder.join("proc/uptime"), format!("{threads} 0\n")).unwrap();
            fs::write(folder.join("proc/stat"), "cpu 1 0 0 9\ncpu0 1 0 0 9\n").unwrap();
            fs::write(folder.join("proc/meminfo"), "MemTotal: 1000 kB\n").unwrap();
        }
        let text = show(&format!("pidstat -H {args} 1 1"), &folders).unwrap();
        let rows: Vec<_> = text.lines().filter(|row| row.ends_with("pool")).collect();
        rows.join("\n")
    };
    // The mean is that of the readings after the first.
    assert_eq!(
        rows("-v", 5),
        "1798000001      5        42       4       0  pool\nAverage:        5        42       4       0  pool"
    );
    let end = "        42      0.00      0.00    4096      36   3.60  pool\n";
    let memory = rows("-r", 1234567);
    assert!(
        memory.starts_with(&format!("1798000001  1234567{end}")),
        "{memory}"
    );
    assert_eq!(rows("-w", 5), "");
    for (uid, who) in [
        (998, "  systemd-network"),
        (0, "      root"),
        // An account without a name.
        (77, "     77"),
    ] {
        let text = rows("-v -U", uid);
        assert!(
            text.starts_with(&format!("1798000001{who}        42 ")),
            "{text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
