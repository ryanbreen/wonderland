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
/// The records of a data file of the made-up system, and its table of reports. These are the
/// lengths and the sums (FNV-1a) of what sadc -S XALL of sysstat 12.7.5 (Debian 13) writes of
/// it, without the times, and without what it leaves after the name of a Fibre Channel adapter.
const STORED: [(usize, u64); 4] = [
    (1512, 0x44db_19ee_7b25_7b64),
    (4403, 0xd530_9b5a_e036_c6a6),
    (4403, 0x6432_3f48_51be_13cd),
    (4403, 0xe2ef_bcfb_5efa_acd8),
];
fn fnv(bytes: &[u8]) -> u64 {
    let step = |sum: u64, &b: &u8| (sum ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, step)
}
/// The three readings as records of Linux, and a data file in the form of sysstat with them.
fn stored(folders: &[PathBuf]) -> (Vec<history::Record>, store::Table, Vec<u8>) {
    let mut wanted = history::Wanted::everything();
    // The file systems are those of the system that runs this.
    wanted.kinds.remove("filesystems");
    let sources = history::sources(&wanted.kinds);
    let records: Vec<_> = (0..)
        .zip(folders)
        .map(|(n, folder)| {
            let time = 1_798_000_000 + n;
            let mut rec = history::Record::sample(&Proc::new(folder), time, &sources).unwrap();
            rec.is_from(b"Linux\0host\x006.1\0aarch64", 0, b"UTC", 3);
            rec
        })
        .collect();
    let table = store::Table::new(&records[0], &wanted.kinds, true);
    let day = records[0].time;
    let mut file = table.start(&records[0], &records[0], day).unwrap();
    for rec in &records {
        file.extend(table.record(rec, true).unwrap());
    }
    (records, table, file)
}
#[test]
fn a_data_file_is_that_of_the_reference() {
    let (dir, folders) = unpack("stored");
    let (records, table, file) = stored(&folders);
    let day = records[0].time;
    let list = &table.start(&records[0], &records[0], day).unwrap()[76 + 336..];
    let mut ours = vec![(list.len(), fnv(list))];
    for rec in &records {
        let mut bytes = table.record(rec, true).unwrap();
        bytes[8..16].fill(0);
        bytes[21..24].fill(0);
        ours.push((bytes.len(), fnv(&bytes)));
    }
    assert_eq!(ours, STORED);
    // The reports of what is read back are those of the reference too.
    let path = dir.join("day");
    fs::write(&path, &file).unwrap();
    let mut wrong = String::new();
    for part in include_str!("../fixture/reports.txt").split("### ").skip(1) {
        let (line, expected) = part.split_once('\n').unwrap();
        let Some(asked) = line.strip_prefix("sadf ") else {
            continue;
        };
        let mut words: Vec<_> = asked.split(' ').map(OsString::from).collect();
        words.insert(1, path.clone().into());
        let mut read = vec![];
        report::run("sadf", &Args::parse("sadf", words).unwrap(), &mut read).unwrap();
        // The file has only the numbers of a disk, which are nobody's here.
        let read = String::from_utf8(read).unwrap();
        let read = read
            .replace("dev259-0", "nvme0n1")
            .replace("dev253-0", "dm-0");
        let read = masked(&read);
        let expected = masked(expected);
        let first = (0..read.len().max(expected.len())).find(|&n| read.get(n) != expected.get(n));
        if let Some(n) = first {
            let [read, expected] = [&read, &expected].map(|lines| lines.get(n));
            wrong += &format!("{line}: line {n}\n{read:?}\n{expected:?}\n");
        }
    }
    fs::remove_dir_all(dir).unwrap();
    assert!(wrong.is_empty(), "{wrong}");
}
/// Neither reading a data file nor adding to it fails badly.
#[test]
fn a_damaged_data_file_is_refused_or_added_to() {
    let (dir, folders) = unpack("damaged");
    let (records, _, file) = stored(&folders[..2]);
    fs::remove_dir_all(dir).unwrap();
    let wanted = history::Wanted::everything();
    bu_damage::run("sadc-file", 3000, 64 << 20, &[file], |bytes| {
        let path = Path::new("file");
        if let Ok(Some((form, _))) = history::Form::read(&mut &*bytes, path, None) {
            // A file can ask for more parts than any has.
            let _ = form.record(&records[1], &wanted);
        }
        let mut rest = bytes;
        if let Ok(mut reader) = sysstat::Reader::new(&mut rest) {
            while let Ok(Some(_)) = reader.read(&mut rest) {}
        }
    });
}
/// The files of a fixture of a suite.
fn fixture(name: &str) -> Vec<Vec<u8>> {
    let json = fs::read_to_string(Path::new("../..").join(name)).unwrap();
    let files = json.split("\"hex\": \"").skip(1);
    let digit = |b: &u8| char::from(*b).to_digit(16).unwrap() as u8;
    let bytes = |hex: &str| {
        let pairs = hex.as_bytes().chunks(2);
        pairs
            .map(|pair| 16 * digit(&pair[0]) + digit(&pair[1]))
            .collect()
    };
    files
        .map(|file| bytes(file.split('"').next().unwrap()))
        .collect()
}
/// The suite of sadf has what these files become. A damaged one gives nothing worse than an
/// error.
#[test]
fn a_damaged_old_file_is_refused_or_converted() {
    let files = fixture("sadf/suite/fixtures/old.json");
    assert_eq!(files.len(), 2);
    for file in &files {
        let mut out = vec![];
        old::convert(&mut &file[..], 100, &mut out).unwrap();
        let mut rest = &out[..];
        let mut reader = sysstat::Reader::new(&mut rest).unwrap();
        let mut samples = 0;
        while let Some(rec) = reader.read(&mut rest).unwrap() {
            samples += usize::from(!rec.get(b"stat").is_empty());
        }
        assert!(samples > 0);
    }
    bu_damage::run("sadf-old", 3000, 64 << 20, &files, |bytes| {
        let mut rest = bytes;
        let _ = old::convert(&mut rest, 100, &mut io::sink());
    });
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
    // A damaged counter at the end of its range.
    assert_eq!(cpu([0, 0, 0, u64::MAX, 0, 0, 0, 0, 0, 0], [0; 10])[9], 100.);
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
    // They go around several times in a day, and the averages are of all of it.
    let late = |time: u64, ms: u64| with(time, "diskstats", &disk(900_000 + time, ms));
    let records = [
        late(10, 1000),
        late(11, 3 << 30),
        late(12, 500),
        late(13, 3 << 30),
        late(14, 700),
    ];
    let text = replay("sar", &["-d"], &records).unwrap();
    // 2^33 - 300 milliseconds for 4 transfers.
    assert_eq!(
        rows(&text, "Average:"),
        ["sda 1.00 4.00 0.00 0.00 4.00 2147483.57 2147483573.00 0.00"],
        "{text}"
    );
    // The readings that -i leaves out still say that one went around, also where the next
    // that it takes has more than the one before.
    let records = [
        late(10, 1000),
        late(12, 3 << 30),
        late(14, 500),
        late(20, 2000),
    ];
    let text = replay("sar", &["-d", "-i", "10"], &records).unwrap();
    // 2^32 + 1000 milliseconds for 10 transfers.
    let expected = "sda 1.00 4.00 0.00 0.00 4.00 429496.83 429496829.60 0.00";
    let found = rows(&text, "");
    let found = found.iter().filter(|row| row.ends_with(expected));
    assert_eq!(found.count(), 2, "{text}");
    // So do those that -s and -e leave out, here in the middle of the day.
    let hour = |n: u64, ms: u64| late(n * 3600, ms);
    let records = [hour(1, 1000), hour(2, 3 << 30), hour(3, 500), hour(4, 2000)];
    let text = replay(
        "sadf",
        &["-d", "-s", "04:00", "-e", "01:00", "--", "-d"],
        &records,
    );
    let text = text.unwrap();
    // 2^32 + 1000 milliseconds in three hours.
    assert!(text.contains(";397.68;"), "{text}");
    // The idle time of a system that has just begun goes back too.
    let records = [
        with(1, "stat", &stat("10 0 0 60 0")),
        with(2, "stat", &stat("60 0 0 59 0")),
    ];
    let text = replay("sadf", &["-p", "--", "-u"], &records).unwrap();
    assert!(text.contains("%user\t100.00"), "{text}");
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
fn half_a_second_rounds_the_interval_up() {
    let records = [(1, "1.00 0\n"), (4, "3.50 0\n")].map(|(time, up)| with(time, "uptime", up));
    let text = replay("sadf", &["-d"], &records).unwrap();
    assert!(text.lines().last().unwrap().contains(";3;"), "{text}");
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
            "sum 490.00 10.00 500.00|5 490.00 10.00 500.00",
            "sum 700.00 10.00 700.00|5 700.00 10.00 700.00"
        ],
        "{text}"
    );
    // Processor 0 did what it did before it went, in the whole time.
    assert_eq!(
        rows(&text, "Average:"),
        ["sum 566.67 3.33 600.00", "5 566.67 3.33 600.00"],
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
        // An empty table has rows without counts, and one that is not there is an error.
        let sums = show("mpstat -I SUM -P 1 1 1", &folders);
        let single = show("mpstat -I CPU -P 1 1 1", &folders);
        assert_eq!((sums.is_ok(), single.is_ok()), (empty, empty));
        if let (Ok(sums), Ok(single)) = (sums, single) {
            assert_eq!(rows(&sums, "Average:"), ["CPU intr/s", "1 0.00"], "{sums}");
            assert_eq!(rows(&single, "Average:"), ["CPU", "1"], "{single}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
/// Compared with sysstat 12.7.5 on a kernel that was built without nodes.
#[test]
fn a_system_without_nodes_ignores_what_is_said_about_them() {
    let (dir, folders) = unpack("nodes");
    for folder in &folders {
        for (cpu, node) in [(0, 0), (1, 0), (2, 1)] {
            let cpu = folder.join(format!("sys/devices/system/cpu/cpu{cpu}"));
            fs::remove_dir(cpu.join(format!("node{node}"))).unwrap();
        }
    }
    for (words, plain) in [
        ("-N ALL 1 1", "1 1"),
        ("-n -N 9 1 1", "1 1"),
        ("-n -I SUM 1 1", "-I SUM 1 1"),
        ("-n -P 1 1 1", "-P 1 1 1"),
    ] {
        let [with, without] =
            [words, plain].map(|words| show(&format!("mpstat {words}"), &folders).unwrap());
        assert_eq!(with, without, "{words}");
    }
    fs::remove_dir_all(dir).unwrap();
}
/// Linux links a processor and its node both ways, and Breenix only from the node.
#[test]
fn mpstat_finds_a_node_by_the_processors_in_its_folder() {
    let (dir, folders) = unpack("node-folders");
    let report = || show("mpstat -N ALL 1 1", &folders).unwrap();
    let wanted = report();
    assert!(wanted.contains(" NODE "), "{wanted}");
    for folder in &folders {
        let system = folder.join("sys/devices/system");
        for (cpu, node) in [(0, 0), (1, 0), (2, 1)] {
            fs::remove_dir(system.join(format!("cpu/cpu{cpu}/node{node}"))).unwrap();
            fs::create_dir_all(system.join(format!("node/node{node}/cpu{cpu}"))).unwrap();
        }
    }
    assert_eq!(report(), wanted);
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
/// Settings as a file with `text` has them, and one without it.
fn settings(dir: &Path, text: &str) -> daily::Settings {
    let file = dir.join("sysstat");
    fs::write(&file, text).unwrap();
    daily::Settings::read(&file).unwrap()
}
#[test]
fn the_settings_are_a_shell_script() {
    let dir = scratch("settings");
    let s = settings(
        &dir,
        "# Settings\nHISTORY=$((4 * 7))\nCOMPRESSAFTER=\"3\" ZIP=/bin/'my zip'\nBASE=/var\n\
         SA_DIR=${BASE}/sa\nSADC_OPTIONS=\"-S DISK\"\nSADC_OPTIONS=\"$SADC_OPTIONS -S SNMP\"\n\
         UMASK=u=rwx,go=\nYESTERDAY=no\nREPORTS=false\nexport TZ=UTC5\nS_TIME_DEF_TIME=UTC\necho hello\n",
    );
    assert_eq!((s.history, s.compress), (Some(28), Some(3)));
    assert_eq!(s.zip, "/bin/my zip");
    assert_eq!(s.dir.as_deref(), Some(Path::new("/var/sa")));
    assert_eq!(s.options, ["-S", "DISK", "-S", "SNMP"]);
    assert_eq!((s.umask, s.yesterday, s.reports), (0o077, false, false));
    // Only what the file exports reaches the programs.
    assert_eq!(s.exported[0].1, "UTC5");
    assert_eq!(s.exported[1].1, "");
    // An empty file is not the same as none.
    assert!(settings(&dir, "").options.is_empty());
    let none = daily::Settings::read(&dir.join("none")).unwrap();
    assert_eq!(none.options, ["-S", "DISK"]);
    assert_eq!(
        (none.umask, none.yesterday, none.reports),
        (0o022, true, true)
    );
    // HISTORY that is no number removes nothing.
    assert_eq!(settings(&dir, "HISTORY=-1").history, None);
    for text in ["exit 0", "UMASK=zz"] {
        fs::write(dir.join("sysstat"), text).unwrap();
        assert!(
            daily::Settings::read(&dir.join("sysstat")).is_err(),
            "{text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn sa1_gives_sadc_the_options_of_the_settings() {
    let dir = scratch("sa1");
    let line = |text: &str, args: &str| {
        let args = args.split_whitespace().map(OsString::from).collect();
        let (words, yesterday) = daily::collector(&settings(&dir, text), args);
        let words: Vec<_> = words.iter().map(|word| word.to_str().unwrap()).collect();
        format!("{}{}", words.join(" "), if yesterday { " <" } else { "" })
    };
    let (short, long) = ("SADC_OPTIONS='-S INT'", "HISTORY=29");
    assert_eq!(line(short, ""), "-S INT -L 1 1");
    assert_eq!(line(short, "60 2 -S IPV6"), "-S INT -L 60 2 -S IPV6");
    assert_eq!(line(short, "--boot"), "-S INT -L");
    assert_eq!(
        line(short, "--sleep pre  suspend"),
        "-S INT -L -C LINUX SLEEP MODE (pre suspend)"
    );
    assert_eq!(line(short, "--rotate"), "-S INT -L 1 1 <");
    assert_eq!(line(short, "--rotate iso"), "-S INT -L -D 1 1 <");
    // An option without the numbers marks a restart, as with Debian's.
    assert_eq!(line(short, "--rotate -D"), "-S INT -L -D <");
    assert_eq!(line(long, ""), "-L -D 1 1");
    fs::remove_dir_all(dir).unwrap();
}
/// Files `age` hours old, in a folder, and in a folder of that.
fn aged(dir: &Path, names: &str, age: u64) {
    fs::create_dir_all(dir.join("sub")).unwrap();
    let time = SystemTime::now() - std::time::Duration::from_secs(age * 3600);
    for name in names.split_whitespace() {
        let file = fs::File::create(dir.join(name)).unwrap();
        file.set_modified(time).unwrap();
    }
}
/// The names of what is there, without the folder and the settings.
fn names(dir: &Path) -> String {
    let list = |dir: &Path| -> Vec<_> {
        let names = fs::read_dir(dir)
            .unwrap()
            .map(|item| item.unwrap().file_name());
        names.map(|name| name.into_string().unwrap()).collect()
    };
    let mut names = list(dir);
    names.extend(
        list(&dir.join("sub"))
            .iter()
            .map(|name| format!("sub/{name}")),
    );
    names.retain(|name| !matches!(name.as_str(), "sub" | "sysstat"));
    names.sort();
    names.join(" ")
}
/// The names and the ages are those that sa2 of sysstat 12.7.5 (Debian 13) removed and
/// compressed, among them those of files that are not its own.
#[test]
fn old_files_go_as_with_the_reference() {
    let dir = scratch("keep");
    let ours = "sa01 sa02.xz sar03 sar04.gz sa20260101 sar20260102.bz2 sa123 sa06.Z sa07.lz \
                sa09.lzo sa2026010 sub/sa13";
    let others =
        "foo sa05.bak sa08.zst sa0a sa1 sa11.foo.gz sa202601011 saXX sar1 sar20260103.xz.1 xsa01";
    aged(&dir, &format!("{ours} {others}"), 20 * 24);
    let all = names(&dir);
    // Nothing goes when one of the settings is wrong.
    for text in ["HISTORY=x\nCOMPRESSAFTER=1", "HISTORY=7\nCOMPRESSAFTER=x"] {
        assert!(daily::keep(&dir, &settings(&dir, text)).is_err());
        assert_eq!(names(&dir), all, "{text}");
    }
    daily::keep(&dir, &settings(&dir, "HISTORY=7")).unwrap();
    assert_eq!(names(&dir), others);

    // One day is 24 hours, and a part of a day does not count.
    let dir = dir.join("sub");
    for (at, age) in [71, 73, 95, 97, 167, 169, 191, 193].iter().enumerate() {
        aged(&dir, &format!("sa0{at} sar0{at}.xz"), *age);
    }
    // This program for ZIP writes its operands to a file.
    let zip = dir.join("sub/zip");
    fs::write(
        &zip,
        "#!/bin/sh\nfor f; do echo \"${f##*/}\"; done > \"${0%/*}/list\"\n",
    )
    .unwrap();
    let mode = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    fs::set_permissions(&zip, mode).unwrap();
    let text = format!("HISTORY=7\nCOMPRESSAFTER=3\nZIP={}", zip.display());
    daily::keep(&dir, &settings(&dir, &text)).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("sub/list")).unwrap(),
        "sa03\nsa04\nsa05\nsa06\n"
    );
    assert!(!names(&dir).contains('7'), "{}", names(&dir));
    let e = daily::keep(
        &dir,
        &settings(&dir, "COMPRESSAFTER=3\nZIP=no-such-program"),
    );
    assert!(e.unwrap_err().to_string().contains("no-such-program"));
    fs::remove_dir_all(dir.parent().unwrap()).unwrap();
}
#[test]
fn a_damaged_file_does_not_replace_the_report_of_the_whole_day() {
    let dir = scratch("sa2");
    let mut bytes = b"BUSA\x01\0\0\x0019700110\0".to_vec();
    for time in [777_600, 777_601, 777_602] {
        one_cpu(time, time * 100).write(&mut bytes).unwrap();
    }
    let lines_of = |dir: &Path| {
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
        ["sar10", "sar19700110"].map(|name| read(name).lines().count())
    };
    let run = |text: &str, args: &[&str]| {
        let args = args.iter().map(OsString::from).collect();
        let o = Args::parse("sa2", args).unwrap();
        // The day after, at 12:00 UTC.
        let result = daily::summarize(&o, &settings(&dir, text), &dir, 777_600 + 43_200 + 86_400);
        result.map(|_| lines_of(&dir))
    };
    fs::create_dir(dir.join("sub")).unwrap();
    // Nothing was kept on that day.
    assert_eq!(run("", &[]).unwrap(), [0, 0]);
    fs::write(dir.join("sa10"), &bytes).unwrap();
    assert_eq!(run("REPORTS=false", &[]).unwrap(), [0, 0]);
    assert_eq!(run("YESTERDAY=no", &[]).unwrap(), [0, 0]);
    assert!(run("", &["-f", "sa10"]).is_err());
    assert_eq!(run("", &[]).unwrap(), [6, 0]);
    // The end of the file is lost.
    fs::write(dir.join("sa10"), &bytes[..bytes.len() - 9]).unwrap();
    assert!(run("", &[]).is_err());
    assert_eq!(lines_of(&dir), [6, 0]);
    // Without an older report, what is left is one.
    fs::remove_file(dir.join("sar10")).unwrap();
    assert!(run("", &[]).is_err());
    assert_eq!(lines_of(&dir), [5, 0]);
    fs::write(dir.join("sa19700110"), &bytes).unwrap();
    assert_eq!(run("HISTORY=29", &["-1"]).unwrap(), [5, 6]);
    // A file that cannot be read is not one that is missing.
    fs::remove_file(dir.join("sa10")).unwrap();
    fs::create_dir(dir.join("sa10")).unwrap();
    assert!(run("", &[]).is_err());
    assert!(!names(&dir).contains(".sar"), "{}", names(&dir));
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn sadc_takes_the_name_of_one_report() {
    let flags = |list: &str| {
        let o = Args::parse("sadc", vec!["-S".into(), list.into()])?;
        history::Wanted::new(&o).map(|wanted| wanted.flags)
    };
    assert_eq!(flags("A_CPU,").unwrap(), 0);
    assert_eq!(flags("A_CPU,A_DISK").unwrap(), flags("DISK").unwrap());
    assert_eq!(flags("A_IRQ,,SNMP").unwrap(), flags("INT,SNMP").unwrap());
    assert!(flags("A_NONE").is_err() && flags("").is_err());
}
/// One that is slow to read the counters for a new file, or for one of the month before, must
/// not take away what another collector wrote meanwhile.
#[test]
fn two_collectors_can_begin_a_file_together() {
    let dir = scratch("begin");
    let now = 1_798_000_000;
    let mut old = b"BUSA\x01\0\0\x0020261101\0".to_vec();
    one_cpu(1, 100).write(&mut old).unwrap();
    for (name, start) in [("new", &b""[..]), ("month", &old)] {
        let path = dir.join(name);
        fs::write(&path, start).unwrap();
        let append = |time: u64, wait: u64, ready: &dyn Fn()| {
            let o = Args::parse("sadc", vec!["1".into(), "1".into()]).unwrap();
            let wanted = history::Wanted::new(&o).unwrap();
            let mut known = history::Known::default();
            history::append(&path, true, now, &o, &wanted, &mut known, |_, _| {
                ready();
                std::thread::sleep(std::time::Duration::from_millis(wait));
                Ok((one_cpu(now + time, time * 100), None))
            })
        };
        std::thread::scope(|scope| {
            let (ready, begun) = std::sync::mpsc::channel();
            // Longer than a collector waits to add to a file that has its start.
            let slow = scope.spawn(move || append(10, 1500, &|| ready.send(()).unwrap()));
            begun.recv().unwrap();
            append(20, 0, &|| ()).unwrap();
            slow.join().unwrap().unwrap();
        });
        let mut samples = history::Samples::open(&path).unwrap();
        let mut times = vec![];
        while let Some(r) = samples.read().unwrap() {
            times.push(r.time - now);
        }
        assert_eq!(times, [10, 20], "{name}");
    }
    fs::remove_dir_all(dir).unwrap();
}
/// Adds a record to a file, as sadc with these options does. `daily` is a time of the day that
/// a daily file is of.
fn add(path: &Path, options: &[&str], daily: Option<u64>, record: &history::Record) -> Result<()> {
    let words = options.iter().map(OsString::from).collect();
    let o = Args::parse("sadc", words).unwrap();
    let wanted = history::Wanted::new(&o).unwrap();
    let (day, mut known) = (daily.unwrap_or(record.time), history::Known::default());
    history::append(
        path,
        daily.is_some(),
        day,
        &o,
        &wanted,
        &mut known,
        |_, _| Ok((record.clone(), None)),
    )
}
/// The times of the samples of a file, or none where it cannot be read to its end.
fn times(path: &Path) -> Option<Vec<u64>> {
    let mut samples = history::Samples::open(path).ok()?;
    let mut times = vec![];
    while let Some(r) = samples.read().ok()? {
        times.push(r.time);
    }
    Some(times)
}
/// What a system that stopped left of the last record would hide each sample after it.
#[test]
fn a_file_is_added_to_after_its_last_whole_record() {
    let dir = scratch("torn");
    let path = dir.join("day");
    let now = 1_798_000_000;
    let samples: Vec<_> = (0..3).map(|n| one_cpu(now + n, 100 * n)).collect();
    let next = one_cpu(now + 9, 900);
    // The form of sysstat, and our own.
    fs::write(&path, b"").unwrap();
    let mut shared = vec![];
    let mut ends = vec![];
    for sample in &samples {
        add(&path, &["1", "1"], None, sample).unwrap();
        shared = fs::read(&path).unwrap();
        ends.push(shared.len());
    }
    let start = ends[0] - (ends[1] - ends[0]);
    let mut own = b"BUSA\x01\0\0\x0020261201\0".to_vec();
    let mut own_ends = vec![];
    for sample in &samples {
        sample.write(&mut own).unwrap();
        own_ends.push(own.len());
    }
    for (file, start, ends) in [(&shared, start, &ends), (&own, 17, &own_ends)] {
        for cut in (0..file.len())
            .step_by(7)
            .chain([start - 1, start, ends[1], file.len()])
        {
            let whole = ends.iter().filter(|&&end| end <= cut).count() as u64;
            let expected: Vec<_> = (0..whole).chain([9]).map(|n| now + n).collect();
            fs::write(&path, &file[..cut]).unwrap();
            add(&path, &["1", "1"], None, &next).unwrap();
            assert_eq!(times(&path), Some(expected.clone()), "cut at {cut}");
            // Room that was never written.
            if cut >= start {
                let end = ends[..whole as usize].last().unwrap_or(&start);
                fs::write(&path, [&file[..*end], &[0; 5000]].concat()).unwrap();
                add(&path, &["1", "1"], None, &next).unwrap();
                assert_eq!(times(&path), Some(expected), "zeros after {cut}");
            }
        }
        // Damage before whole records takes none of them away.
        let mut damaged = file.clone();
        let at = if start == 17 {
            ends[0] + 3
        } else {
            ends[0] + 20
        };
        damaged[at] = 99;
        fs::write(&path, &damaged).unwrap();
        let error = add(&path, &["1", "1"], None, &next).unwrap_err();
        let error = history::FileError::of(&error);
        assert!(matches!(error, Some(history::FileError::Invalid(_))));
        assert_eq!(fs::read(&path).unwrap(), damaged);
        add(&path, &["-F", "1", "1"], None, &next).unwrap();
        assert_eq!(times(&path), Some(vec![now + 9]));
    }
    fs::remove_dir_all(dir).unwrap();
}
/// A record of more than 2 MB, the first of its file, is no less torn than a short one.
#[test]
fn a_long_record_can_be_torn_too() {
    let path = scratch("long").join("day");
    let now = 1_798_000_000;
    let (short, mut long) = (one_cpu(now + 1, 100), one_cpu(now, 0));
    long.fields.insert(b"comment".to_vec(), vec![b'a'; 5 << 20]);
    let mut own = b"BUSA\x01\0\0\x0020261201\0".to_vec();
    long.write(&mut own).unwrap();
    // The form of sysstat, with a table of many disks.
    let _ = fs::remove_file(&path);
    let line = |n| format!("8 {n} sd{n} 1 2 3 4 5 6 7 8 9 10 11\n");
    let disks: String = (0..60_000).map(line).collect();
    let mut wide = one_cpu(now, 0);
    wide.fields.insert(b"diskstats".to_vec(), disks.into());
    add(&path, &["-S", "XDISK", "1", "1"], None, &wide).unwrap();
    let shared = fs::read(&path).unwrap();
    for file in [own, shared] {
        assert!(file.len() > 4 << 20, "{}", file.len());
        fs::write(&path, &file[..file.len() - 9]).unwrap();
        add(&path, &["1", "1"], None, &short).unwrap();
        assert_eq!(times(&path), Some(vec![now + 1]));
    }
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
/// A collector that holds a file has the part that it has written of a record to itself, for as
/// long as it takes. The other one changes nothing, and says so.
#[test]
fn who_does_not_hold_the_file_leaves_it_alone() {
    use std::{io::Write as _, os::fd::AsFd as _};
    let path = scratch("held").join("day");
    let now = 1_798_000_000;
    let samples: Vec<_> = (0..4).map(|n| one_cpu(now + n, 100 * n)).collect();
    add(&path, &["1", "1"], None, &samples[0]).unwrap();
    let start = fs::read(&path).unwrap();
    add(&path, &["1", "1"], None, &samples[1]).unwrap();
    let whole = fs::read(&path).unwrap();
    let half = start.len() + (whole.len() - start.len()) / 2;
    fs::write(&path, &whole[..half]).unwrap();
    let mut slow = fs::File::options().append(true).open(&path).unwrap();
    bu_sys::lock_exclusive(slow.as_fd()).unwrap();
    for options in [&["1", "1"][..], &["-F", "1", "1"], &["-L", "1", "1"]] {
        let error = add(&path, options, None, &samples[2]).unwrap_err();
        let busy = matches!(
            history::FileError::of(&error),
            Some(history::FileError::Busy(_))
        );
        assert!(busy || options[0] == "-L" && error.kind() == io::ErrorKind::WouldBlock);
        assert_eq!(fs::read(&path).unwrap(), whole[..half]);
    }
    slow.write_all(&whole[half..]).unwrap();
    drop(slow);
    add(&path, &["1", "1"], None, &samples[3]).unwrap();
    assert_eq!(times(&path), Some(vec![now, now + 1, now + 3]));
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
/// What a collector remembers of a file is of no use after someone began it anew.
#[test]
fn a_file_that_began_anew_is_read_from_its_start() {
    let path = scratch("anew").join("day");
    let now = 1_798_000_000;
    let o = Args::parse("sadc", ["-F", "1", "9"].map(Into::into).to_vec()).unwrap();
    let wanted = history::Wanted::new(&o).unwrap();
    let mut known = history::Known::default();
    let mut collect = |sample: &history::Record| {
        let build = |_: &_, _| Ok((sample.clone(), None));
        history::append(&path, false, sample.time, &o, &wanted, &mut known, build).unwrap();
        times(&path).unwrap()
    };
    let of = |n: u64, arch: &[u8]| {
        let mut sample = one_cpu(now + n, 100 * n);
        sample.is_from(&[b"Linux\0h\x006.1\0", arch].concat(), 0, b"UTC", 1);
        sample
    };
    // A file of another machine that has only a restart, which is shorter than a sample.
    let mut mark = restart(now, b"1");
    mark.is_from(b"Linux\0h\x006.1\0x86_64", 0, b"UTC", 1);
    let other = |_: &_, _| Ok((mark.clone(), Some(of(0, b"x86_64"))));
    let mut first = history::Known::default();
    history::append(&path, false, now, &o, &wanted, &mut first, other).unwrap();
    assert_eq!(times(&path), Some(vec![now]));
    for n in 1..=3 {
        let expected: Vec<_> = (1..=n).map(|n| now + n).collect();
        assert_eq!(collect(&of(n, b"aarch64")), expected);
    }
    // Another collector did it.
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"").unwrap();
    add(&path, &["1", "1"], None, &one_cpu(now + 4, 1)).unwrap();
    add(&path, &["1", "1"], None, &one_cpu(now + 5, 2)).unwrap();
    assert_eq!(collect(&of(6, b"aarch64")), [now + 4, now + 5, now + 6]);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
/// The file of the day before is of that day, whatever the zone is and however often it is
/// added to after midnight. The next month begins it anew.
#[test]
fn a_rotation_keeps_the_day_of_the_file() {
    let dir = scratch("turn");
    let hour = 3600;
    // Midnight of 1 December 2026, and of 1 January 2027.
    for (midnight, day, later) in [
        (1_796_083_200u64, "2026-11-30", "202612"),
        (1_798_761_600, "2026-12-31", "202701"),
    ] {
        for ahead in [-11 * hour, -5 * hour, 0, 19_800, 13 * hour, 14 * hour] {
            let path = dir.join(format!("{later}{ahead}"));
            let sample = |local: u64| {
                let mut sample = one_cpu(local.checked_add_signed(-ahead).unwrap(), local % 1000);
                sample.is_from(b"Linux\0h\x006.1\0aarch64", ahead, b"ABC", 1);
                sample
            };
            let samples = [2, 3, 5].map(|n| sample(midnight + n));
            for sample in &samples {
                add(&path, &["1", "1"], Some(midnight - 86400), sample).unwrap();
            }
            let expected = samples.each_ref().map(|sample| sample.time);
            assert_eq!(times(&path), Some(expected.to_vec()), "{later} {ahead}");
            let mut file = history::Samples::open(&path).unwrap();
            let (_, start) = file.about();
            let start = start.unwrap();
            let shown = |r: &history::Record, form: &str| {
                export::at(
                    r.time.checked_add_signed(r.offset().unwrap()).unwrap(),
                    form,
                )
                .unwrap()
            };
            assert_eq!(shown(&start, "%Y-%m-%d"), day);
            while let Some(r) = file.read().unwrap() {
                assert_eq!(r.offset(), Some(ahead), "{later} {ahead}");
                assert_eq!(shown(&r, "%Y%m"), later);
            }
            // The same name a month later, on the last day that both months have.
            let next = sample(midnight + 27 * 86400);
            add(&path, &["1", "1"], Some(midnight + 27 * 86400), &next).unwrap();
            assert_eq!(times(&path), Some(vec![next.time]));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn a_file_of_another_machine_or_form_is_not_added_to() {
    let dir = scratch("machine");
    let path = dir.join("day");
    let now = 1_798_000_000;
    let of = |system: &[u8], cpus: u32| {
        let mut sample = one_cpu(now + 1, 100);
        sample.is_from(system, 0, b"UTC", cpus);
        sample
    };
    add(&path, &["1", "1"], None, &one_cpu(now, 0)).unwrap();
    let first = fs::read(&path).unwrap();
    // A new kernel, another processor, and another host name are no other machine.
    for system in [
        &b"Linux\0h\x006.2\0aarch64"[..],
        b"Linux\0other\x006.1\0aarch64",
    ] {
        for options in [&["1", "1"][..], &["-F", "1", "1"]] {
            fs::write(&path, &first).unwrap();
            add(&path, options, None, &of(system, 2)).unwrap();
            assert_eq!(times(&path), Some(vec![now, now + 1]));
        }
    }
    for system in [
        &b"FreeBSD\0h\x006.1\0aarch64"[..],
        b"Linux\0h\x006.1\0x86_64",
    ] {
        fs::write(&path, &first).unwrap();
        let error = add(&path, &["1", "1"], None, &of(system, 1)).unwrap_err();
        let error = history::FileError::of(&error);
        assert!(matches!(error, Some(history::FileError::Elsewhere(..))));
        assert_eq!(fs::read(&path).unwrap(), first);
        add(&path, &["-F", "1", "1"], None, &of(system, 1)).unwrap();
        assert_eq!(times(&path), Some(vec![now + 1]));
    }
    // A daily file in an older form, or with other reports, is only in the way in its month.
    let mut others = fixture("sadf/suite/fixtures/old.json");
    let mut table = first;
    // The form of the first report.
    table[76 + 336 + 4] = 0x7f;
    others.push(table);
    for file in others {
        let day = (1..=12).map(|month| {
            let text = format!("2026{month:02}01");
            let midnight = sysstat::days(2026, month, 1) as u64 * 86400;
            (text, midnight)
        });
        let mut anew = 0;
        for (month, midnight) in day {
            fs::write(&path, &file).unwrap();
            let sample = one_cpu(midnight + 60, 1);
            match add(&path, &["1", "1"], Some(midnight), &sample) {
                Ok(()) => anew += 1,
                Err(e) => {
                    let e = history::FileError::of(&e);
                    assert!(
                        matches!(e, Some(history::FileError::Blocked(..))),
                        "{month}"
                    );
                    assert_eq!(fs::read(&path).unwrap(), file);
                }
            }
        }
        assert_eq!(anew, 11);
    }
    fs::remove_dir_all(dir).unwrap();
}
/// Numbers that ask for far more than a file holds, or for a time that no clock shows.
#[test]
fn a_crafted_file_is_an_error() {
    let mut sample = one_cpu(1_798_000_000, 100);
    sample.fields.insert(b"cpus".to_vec(), b"65535".to_vec());
    let rows = "\n1:".repeat(200_000);
    let wide = format!("0{}", "\t1".repeat(200_000));
    for (source, text) in [(&b"interrupts"[..], rows), (b"freq", wide)] {
        let mut sample = sample.clone();
        sample.fields.insert(source.to_vec(), text.into_bytes());
        let mut bytes = vec![];
        sample.write(&mut bytes).unwrap();
        assert!(history::Record::read(&mut &bytes[..]).is_err());
    }
    let mut file = fixture("sar/suite/fixtures/sysstat.json").remove(0);
    file[76 + 7] = 0x80;
    assert!(sysstat::Reader::new(&mut &file[..]).is_err());
}
/// The files of sysstat before 11.7 have each interrupt for all processors together, and a sum
/// of their own.
#[test]
fn the_interrupts_of_an_old_file_are_shown() {
    let interrupts = |time: u64, counts: [u64; 3]| {
        let [sum, first, second] = counts;
        let mut sample = one_cpu(time, 100 * time);
        let text = format!("all\nsum: {sum}\n0: {first}\n1: {second}\n");
        let name = b"interrupts".to_vec();
        sample.fields.insert(name, text.into_bytes());
        sample
    };
    let records = [interrupts(10, [50, 1, 2]), interrupts(20, [150, 21, 32])];
    let text = replay("sar", &["-I", "ALL"], &records).unwrap();
    let rows: Vec<Vec<_>> = text
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    for row in [
        ["sum", "10.00"],
        ["0", "2.00"],
        ["1", "3.00"],
        ["INTR", "all"],
    ] {
        assert!(
            rows.iter().any(|words| words.ends_with(&row)),
            "{row:?}: {text}"
        );
    }
    let text = replay("sadf", &["-r", "--", "-I", "ALL"], &records).unwrap();
    assert!(text.contains(" INTR; sum; all; 50; 150;"), "{text}");
    // Those that the file itself has.
    let old = fixture("sadf/suite/fixtures/old.json").remove(1);
    let mut file = vec![];
    old::convert(&mut &old[..], 100, &mut file).unwrap();
    let mut rest = &file[..];
    let mut reader = sysstat::Reader::new(&mut rest).unwrap();
    let mut found = false;
    while let Some(r) = reader.read(&mut rest).unwrap() {
        found |= r.get(b"interrupts").starts_with(b"all\nsum: 501");
    }
    assert!(found);
}
/// The clock goes ahead between two readings, and the times below a picture with it.
#[test]
fn a_picture_has_the_clock_of_each_moment() {
    let sample = |time: u64, ahead: i64| {
        let mut sample = one_cpu(time, time % 100_000);
        sample.is_from(b"Linux\0h\x006.1\0aarch64", ahead, b"ABC", 1);
        sample
    };
    // From 05:00 to 08:00 of UTC, with an hour more from 07:00 on.
    let start = 1_798_000_000 - 1_798_000_000 % 86400 + 5 * 3600;
    let readings = [(0, -5), (1, -5), (2, -4), (3, -4)];
    let records = readings.map(|(n, ahead)| sample(start + n * 3600, ahead * 3600));
    let text = replay("sadf", &["-g", "-t", "--", "-u"], &records).unwrap();
    for time in ["00:00:00", "01:48:00", "03:06:00", "04:00:00"] {
        assert!(text.contains(&format!(">{time}<")), "{time}: {text}");
    }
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
/// What this program cannot read of a file of sysstat is an error or a warning, never a
/// report of something else.
#[test]
fn a_file_of_sysstat_says_what_it_cannot_give() {
    let file = fixture("sar/suite/fixtures/sysstat.json").remove(0);
    let dir = scratch("sysstat");
    let path = dir.join("day");
    let report = |args: &[&str], change: &[(usize, u8)]| {
        let mut file = file.clone();
        for &(at, byte) in change {
            file[at] = byte;
        }
        fs::write(&path, file).unwrap();
        let args = args.iter().map(OsString::from);
        let args = args.chain([path.clone().into()]).collect();
        let mut out = Vec::new();
        let o = args::Args::parse("sadf", args)?;
        report::run("sadf", &o, &mut out)?;
        Ok::<_, io::Error>(String::from_utf8(out).unwrap())
    };
    let whole = report(&["-H"], &[]).unwrap();
    assert!(whole.contains("\n01: [8b] A_CPU "), "{whole}");
    // Another order of bytes, another version of the format, a long of 4 bytes, and more
    // after the records.
    let start = 76;
    for (change, why) in [
        (
            vec![(0, 0xd5), (1, 0x96), (2, 0x21), (3, 0x75)],
            "order of bytes",
        ),
        (vec![(start + 66, 4)], "32 bits"),
        (vec![(start + 60, 1)], "not known"),
    ] {
        let error = report(&["-p"], &change).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
    let error = report(&["-p"], &[(2, 0x71)]).unwrap_err();
    assert!(matches!(
        history::FileError::of(&error),
        Some(history::FileError::Old(_, 0x2171, [12, 7, 5, 0]))
    ));
    // The form of the second report, of -w, is a later one. The others are still there.
    let table = start + 336;
    let place = |id: usize| {
        let mut ids = file[table..].chunks(36).map(|line| usize::from(line[0]));
        ids.position(|n| n == id).unwrap()
    };
    let later = [(table + 36 + 4, 0x8c)];
    let absent = report(&["-p"], &later).unwrap();
    assert!(absent.contains("all\t%user\t"), "{absent}");
    let samples = history::Samples::open(&path).unwrap();
    let list: Vec<_> = activity::ACTIVITIES.iter().collect();
    assert_eq!(samples.unknown(&list), ["tasks"]);
    // A report is not made up from what another one of the same source has.
    let later = |id: usize| [(table + 36 * place(id) + 4, 0x7f)];
    let text = report(&["-p", "--", "-n", "DEV,EDEV"], &later(13)).unwrap();
    assert!(text.contains("\trxpck/s\t"), "{text}");
    assert!(!text.contains("\trxerr/s\t"), "{text}");
    let text = report(&["-p", "--", "-d", "-b"], &later(6)).unwrap();
    assert!(text.contains("\t%util\t"), "{text}");
    assert!(!text.contains("\trtps\t"), "{text}");
    // The swap space is in the report of the memory.
    assert!(report(&["-p", "--", "-S"], &later(7)).is_err());
    let samples = history::Samples::open(&path).unwrap();
    assert_eq!(samples.unknown(&list), ["memory", "swap"]);
    // Without the times of the processors the interrupts are still counted.
    let interrupts = ["-p", "--", "-I", "SUM", "-P", "ALL"];
    let whole = report(&interrupts, &[]).unwrap();
    assert!(whole.contains("\tsum\t"), "{whole}");
    assert_eq!(report(&interrupts, &later(1)).unwrap(), whole);
    fs::remove_dir_all(dir).unwrap();
}
