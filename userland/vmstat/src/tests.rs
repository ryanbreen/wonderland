use super::*;
use std::fs;

#[path = "../tests/data/reports.rs"]
#[expect(
    dead_code,
    reason = "vmstat only consumes the slab report, not the lock report"
)]
mod reports;

const EVERY_ROW: Heading = Heading {
    every: Some(21),
    shown: false,
};
fn text(report: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> String {
    let mut out = Vec::new();
    report(&mut out).unwrap();
    String::from_utf8(out).unwrap()
}

/// The report of a kernel that this file writes out reads as one of Linux does.
#[test]
fn slabs_from_kernel_report() {
    let mut report = String::from(reports::HEADER);
    reports::slab(&mut report, "sample", 1024, 8, 2, 3, 1, 10).unwrap();
    let out = text(|out| slabs(report.as_bytes(), &EVERY_ROW, out));
    assert_eq!(
        out,
        "Cache                       Num  Total   Size  Pages\n\
         sample                       10     24   1024      8\n"
    );
}

/// procps 4.0.4 (Debian 13) on the same file, mounted over /proc/slabinfo.
#[test]
fn slabs_match_the_reference() {
    let report = b"slabinfo - version: 2.1
# name            <active_objs> <num_objs> <objsize> <objperslab> <pagesperslab> : tunables <limit> <batchcount> <sharedfactor> : slabdata <active_slabs> <num_slabs> <sharedavail>
kmalloc-8k           452    456   8192    4    8 : tunables    0    0    0 : slabdata    114    114      0
AF_VSOCK              12     25   1280   25    8 : tunables    0    0    0 : slabdata      1      1      0
cache_with_a_name_past_the_column 123456789 123456789 12345678 14 15 : tunables 16 17 18 : slabdata 19 110 111
";
    assert_eq!(
        text(|out| slabs(report, &EVERY_ROW, out)),
        "Cache                       Num  Total   Size  Pages
AF_VSOCK                     12     25   1280     25
cache_with_a_name_past_t 123456789 123456789 12345678     14
kmalloc-8k                  452    456   8192      4
"
    );
}

/// The devices of a diskstats file, against what procps 4.0.4 (Debian 13) prints with the
/// same file mounted over /proc/diskstats and the same directories in /sys/block.
#[test]
fn disk_reports_match_the_reference() {
    const STATS: &str = "   7       0 loop0 66591 2698 1652042 3765 28944 46117 9385101 612829 0 24312 616594 0 0 0 0 0 0
 254       0 vda 543584 202903 20354324 399445 19041982 24046054 823236144 15429956 2017 4796001 20926999 12 0 4096 7 0 0
 254       1 vda1 479055 202761 15730564 399003 19040926 24046054 823136584 15429301 0 4795980 15828305 12 0 4096 7
 259       0 nvme0n1 18446744073709551615 1 123456789012 4294967296 5 6 7 8 9 10 11
";
    let root = std::env::temp_dir().join(format!("vmstat-disks-{}", std::process::id()));
    fs::create_dir_all(root.join("proc")).unwrap();
    fs::write(root.join("proc/diskstats"), STATS).unwrap();
    // Without sysfs the names alone say which is a partition.
    let named = disk::read(&Proc::new(&root)).unwrap();
    for name in ["loop0", "vda", "nvme0n1"] {
        fs::create_dir_all(root.join("sys/block").join(name)).unwrap();
    }
    let disks = disk::read(&Proc::new(&root)).unwrap();
    fs::remove_dir_all(&root).unwrap();
    let table = |wide| text(|out| disk::table(out, &disks, &EVERY_ROW, wide, None));
    assert_eq!(
        table(false),
        "disk- ------------reads------------ ------------writes----------- -----IO------
       total merged sectors      ms  total merged sectors      ms    cur    sec
loop0  66591   2698 1652042    3765  28944  46117 9385101  612829      0     24
vda   543584 202903 20354324  399445 19041982 24046054 823236144 15429956      2   4796
nvme0n1 18446744073709551615      1 123456789012 4294967296      5      6       7       8      0      0
"
    );
    assert_eq!(
        table(true),
        "disk- -------------------reads------------------- -------------------writes------------------ ------IO-------
          total    merged     sectors          ms     total    merged     sectors          ms     cur     sec
loop0     66591      2698     1652042        3765     28944     46117     9385101      612829       0      24
vda      543584    202903    20354324      399445  19041982  24046054   823236144    15429956       2    4796
nvme0n1 18446744073709551615         1 123456789012  4294967296         5         6           7           8       0       0
"
    );
    for disks in [&disks, &named] {
        assert_eq!(
            text(|out| disk::sum(out, disks)),
            "            3 disks
            1 partitions
       610174 total reads
       205602 merged reads
 123478795378 read sectors
   4295370506 milli reading
     19070931 writes
     24092177 merged writes
    832621252 written sectors
     16042793 milli writing
            2 inprogress IO
         4820 milli spent IO
        21542 milli weighted IO
"
        );
    }
    let partition = |name: &str| {
        let disk = disk::find(&disks, name.as_bytes()).unwrap_or_else(|_| panic!("{name}"));
        text(|out| disk::partition(out, disk, true, true))
    };
    assert_eq!(
        partition("vda1"),
        "vda1            reads      read sectors      writes  requested writes
               479055          15730564    19040926         823136584
"
    );
    assert_eq!(
        partition("nvme0n1"),
        "nvme0n1         reads      read sectors      writes  requested writes
 18446744073709551615      123456789012           5                 7
"
    );
}

/// The reference repeats its headings where a device's place in the whole list, partitions
/// included, is a multiple of the rows that fit. With -n it prints them once.
#[test]
fn headings_repeat_by_place() {
    let mut stats = String::new();
    for i in 0..45 {
        reports::disk(&mut stats, 7, i, format_args!("loop{i}"), &[1; 11]).unwrap();
        reports::disk(&mut stats, 7, i, format_args!("loop{i}p1"), &[1; 11]).unwrap();
    }
    let root = std::env::temp_dir().join(format!("vmstat-headings-{}", std::process::id()));
    fs::create_dir_all(root.join("proc")).unwrap();
    fs::write(root.join("proc/diskstats"), stats).unwrap();
    let disks = disk::read(&Proc::new(&root)).unwrap();
    fs::remove_dir_all(&root).unwrap();
    let above = |heading: &Heading| {
        let table = text(|out| disk::table(out, &disks, heading, false, None));
        let lines = table.lines().collect::<Vec<_>>();
        lines
            .windows(3)
            .filter(|w| w[0].starts_with("disk-"))
            .map(|w| w[2].split(' ').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(above(&EVERY_ROW), ["loop0", "loop21", "loop42"]);
    let once = |shown| Heading { every: None, shown };
    assert_eq!(above(&once(false)), ["loop0"]);
    assert_eq!(above(&once(true)), [""; 0]);
}

#[test]
fn rates_and_missing_active() {
    let read = |dir: &str| {
        Sample::read(&Proc::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir),
        ))
        .unwrap()
    };
    let a = read("before");
    let b = read("after");
    assert_eq!(
        b.values(Some(&a), 2., true, b'K').join(" "),
        "1 1 64 512 - - 4 8 6 10 11 17 20 30 40 10 0 0"
    );
    assert_eq!(
        a.values(None, 10., false, b'K').join(" "),
        "0 0 64 512 32 72 0 0 2 3 10 20 10 20 70 0 0 0"
    );
}

/// vmstat -p looks the name up in the kernel's diskstats report. bcapture's
/// record of the reference (the partition case in suite/golden/ORACLE) answers
/// `vmstat -p missing` with "Disk/Partition missing not found" and status 1.
#[test]
fn partition_lookup_matches_whole_names_as_bytes() {
    let mut stats = String::new();
    reports::disk(&mut stats, 8, 0, "vda", &[1; 11]).unwrap();
    reports::disk(&mut stats, 8, 1, "vda1", &[1; 11]).unwrap();
    let mut stats = stats.into_bytes();
    stats.extend_from_slice(b"   8       2 vd\xff 1 1 1 1 1 1 1 1 1 1 1\n");
    let disks = disk::parse(&stats).unwrap();
    for name in [b"vda".as_slice(), b"vda1", b"vd\xff"] {
        assert!(disk::find(&disks, name).is_ok());
    }
    for name in [b"missing".as_slice(), b"vd", b"vda2", b"\xfe"] {
        let want = [b"Disk/Partition ", name, b" not found"].concat();
        assert_eq!(disk::find(&disks, name).err(), Some(want));
    }
    // A line cut short is not a report, and neither is an empty one.
    assert!(disk::parse(b"8 0 vda 1 2 3 4\n").is_none());
    assert!(disk::parse(b"").is_none());
}
