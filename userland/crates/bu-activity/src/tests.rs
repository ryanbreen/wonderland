use super::*;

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
    header(&mut out, 0, 2, &decoded.system().unwrap()).unwrap();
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
    let dir = scratch(&format!("{name}-{}", args.join("")));
    let path = dir.join("sa01");
    let mut bytes = b"BUSA\x01\0\0\0".to_vec();
    bytes.extend_from_slice(b"19700101\0");
    for r in records {
        r.write(&mut bytes)?;
    }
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
    result.map(|_| String::from_utf8_lossy(&out).into_owned())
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
/// A report has a process whose threads, descriptors, or memory went down, and a long
/// name or number stays apart from the time before it, as in sysstat 12.7.5.
#[test]
fn pidstat_reports_a_process_that_shrinks_and_keeps_columns_apart() {
    let dir = scratch("pidstat");
    let process = dir.join("proc/42");
    fs::create_dir_all(dir.join("etc")).unwrap();
    fs::create_dir_all(process.join("fd")).unwrap();
    let write = |threads: u32, uid: u32| {
        let size = threads * 1024 * 1024;
        let stat = format!("42 (pool) S 1 1 1 0 -1 0 7 0 0 0 5 5 0 0 20 0 {threads} 0 9 {size} 9");
        fs::write(process.join("stat"), stat + &" 0".repeat(28)).unwrap();
        fs::write(process.join("status"), format!("Uid:\t{uid}\t{uid}\n")).unwrap();
    };
    let passwd = "systemd-network:x:998:998::/:/bin/sh\nroot:x:0:0::/:/bin/sh\n";
    fs::write(dir.join("etc/passwd"), passwd).unwrap();
    let rows = |args: &[&str], uid| {
        write(8, uid);
        let args = args.iter().map(OsString::from).collect();
        let options = Args::parse("pidstat", args).unwrap();
        task::reports(&dir, &options, || write(4, uid)).unwrap()
    };
    let [row, average] = rows(&["-v"], 5);
    assert_eq!(row, "1798000000      5        42       4       0  pool\n");
    // The mean of the readings with eight and four threads.
    assert_eq!(
        average,
        "Average:        5        42       6       0  pool\n"
    );
    let [row, average] = rows(&["-r"], 1234567);
    let end = "        42      0.00      0.00    4096      36   0.00  pool\n";
    assert_eq!(row, format!("1798000000  1234567{end}"));
    assert!(average.contains("    6144      36 "), "{average}");
    assert_eq!(rows(&["-w"], 5), ["", ""]);
    let end = "        42       4       0  pool\n";
    for (uid, who) in [
        (998, "  systemd-network"),
        (0, "      root"),
        // An account without a name.
        (77, "     77"),
    ] {
        let [row, _] = rows(&["-v", "-U"], uid);
        assert_eq!(row, format!("1798000000{who}{end}"));
    }
    fs::remove_dir_all(dir).unwrap();
}
