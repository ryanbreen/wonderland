use super::*;
use std::fs;

fn settings(width: Option<usize>, height: Option<usize>) -> Settings {
    Settings {
        width,
        height,
        charset: Charset::Utf8,
        format: None,
        personality: Personality::named(|_| None),
    }
}

#[test]
fn snapshot() {
    let root = std::env::temp_dir().join(format!("ps-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let proc = bu_proc::Proc::new(&root);
    for (pid, parent, name, uid, ticks) in [
        (1, 0, "init", 0, 0),
        (2, 1, "parent", 2, 200),
        (3, 2, "leaf", 2, 1000),
        (4, 2, "peer", 3, 90),
    ] {
        let dir = proc.process(pid);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("stat"),
            format!(
                "{pid} ({name}) S {parent} 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0 100 10240 2"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("status"),
            format!("Uid:\t{uid} {uid} {uid} {uid}\nGid:\t1 1 1 1\n"),
        )
        .unwrap();
        fs::write(dir.join("cmdline"), b"program\0\x1b\n\xff\0").unwrap();
    }
    // Breenix allocates thread IDs independently of process IDs.
    for (pid, tid, name, ticks) in [
        (2, 7, "launcher_main", 200),
        (3, 3, "launcher_main", 100),
        (3, 9, "worker", 200),
    ] {
        let dir = proc.process(pid).join(format!("task/{tid}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("stat"),
            format!("{tid} ({name}) S 2 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 2 0 100 10240 2"),
        )
        .unwrap();
    }
    let run = |args: &[&str]| {
        let mut out = Vec::new();
        execute(
            &proc,
            3,
            args.iter().map(|a| a.as_bytes()).collect(),
            &settings(None, None),
            &mut out,
        )
        .unwrap();
        out
    };
    fs::write(root.join("proc/uptime"), "21.00 0.00\n").unwrap();
    fs::write(root.join("proc/meminfo"), "MemTotal: 800 kB\n").unwrap();
    assert_eq!(
        run(&["-eo", "pid,ppid,user,%cpu,%mem,etime,comm", "--sort=-%cpu"])
            .split(|&x| x == b'\n')
            .nth(1)
            .unwrap(),
        b"      3       2 2        50.0  1.0       00:20 leaf"
    );
    assert_eq!(
        run(&["-u2", "--forest", "-o", "comm="]),
        b"parent\n \\_ leaf\n"
    );
    assert_eq!(run(&["-p3", "-oargs="]), b"program ? ?\n");
    assert!(run(&["aux"]).starts_with(b"USER         PID %CPU %MEM"));
    assert!(run(&["-ef"]).ends_with(b"program ? ?\n"));
    assert_eq!(
        run(&["axk-pid", "--headers", "--rows=3", "-o", "comm"]),
        b"COMMAND\npeer\nleaf\nCOMMAND\nparent\ninit\n"
    );
    assert_eq!(run(&["-p2,3", "-H", "-o", "comm="]), b"parent\n  leaf\n");
    assert_eq!(
        run(&["-p2", "-o", "comm=", "--width=3", "-ww"]),
        b"parent\n"
    );
    fs::write(
        proc.process(2).join("status"),
        "Uid: 2 2 2 2\nGid: 1 1 1 1\nSigCgt: 0000000000000006\n",
    )
    .unwrap();
    let signals = run(&["s", "-p2", "--width=80", "--no-headers"]);
    assert!(
        signals.ends_with(b"00000006 S    ?          0:02 progr\n"),
        "{signals:?}"
    );
    for (layout, width) in [("X", "80"), ("-lF", "80"), ("-F", "60")] {
        let output = run(&[layout, "-p2", "--width", width]);
        assert!(
            output.ends_with(b"00:00:02 program ? ?\n") || output.ends_with(b"0:02 program ? ?\n"),
            "{layout}"
        );
    }
    fs::write(
        proc.process(4).join("stat"),
        "4 (peer) S 2 1 1 0 -1 0 0 0 0 0 90 0 0 0 30 10 1 0 100 10240 2",
    )
    .unwrap();
    for (layout, expected) in [
        ("-l", "90"),
        ("-ly", "90"),
        ("-lf", "90"),
        ("l", "30"),
        ("-lc", "9"),
    ] {
        let listing = run(&[layout, "-p4", "--delimiter=|"]);
        let mut lines = listing.split(|&b| b == b'\n');
        let pri = lines
            .next()
            .unwrap()
            .split(|&b| b == b'|')
            .position(|h| h == b"PRI")
            .unwrap();
        assert_eq!(
            lines.next().unwrap().split(|&b| b == b'|').nth(pri),
            Some(expected.as_bytes()),
            "{layout}"
        );
    }
    for flags in ["aux", "ax", "axu", "au"] {
        assert_eq!(run(&[&format!("-{flags}")]), run(&[flags]));
    }
    assert_eq!(run(&["3"]), run(&["p", "3"]));
    assert_eq!(
        run(&["-e", "--forest", "-o", "comm="]),
        b"init\nparent\n \\_ leaf\n \\_ peer\n"
    );
    // FreeBSD lists the kernel as process 0, which is its own parent.
    let kernel = proc.process(0);
    fs::create_dir(&kernel).unwrap();
    fs::write(
        kernel.join("stat"),
        "0 (kernel) S 0 0 0 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0",
    )
    .unwrap();
    fs::write(kernel.join("status"), "Uid:\t0 0 0 0\nGid:\t0 0 0 0\n").unwrap();
    assert_eq!(
        run(&["-e", "--forest", "--sort=-pid", "-o", "comm="]),
        b"kernel\ninit\nparent\n \\_ peer\n \\_ leaf\n"
    );
    fs::remove_dir_all(kernel).unwrap();
    fs::write(
        proc.process(4).join("cmdline"),
        b"abcdefghijklmnopqrstuvwxyz012345\0",
    )
    .unwrap();
    assert_eq!(
        run(&["-p4", "-o", "cmd=,comm="]),
        b"abcdefghijklmnopqrstuvwxyz0 peer\n"
    );
    assert_eq!(
        run(&["-p4", "-o", "comm:2=,args="]),
        b"pe abcdefghijklmnopqrstuvwxyz012345\n"
    );
    fs::write(
        proc.process(4).join("stat"),
        "4 (persistent-inst) S 2 1 1 0",
    )
    .unwrap();
    assert_eq!(
        run(&["-C", "persistent-install", "-o", "comm="]),
        b"persistent-inst\n"
    );
    for (width, expected) in [(None, None), (Some(80), Some(132)), (Some(160), Some(160))] {
        assert_eq!(
            Options::read(&[b"auxw"], &settings(width, None), &proc)
                .unwrap()
                .width,
            expected
        );
    }
    fs::write(
        proc.process(2).join("status"),
        b"Name:\tevil\nx\nPid:\t2\nUid:\t2 2\nGid:\t1 1\n",
    )
    .unwrap();
    fs::write(proc.process(4).join("status"), "Process 4 not found\n").unwrap();
    assert_eq!(run(&["-eo", "comm="]), b"init\nparent\nleaf\n");
    assert_eq!(
        run(&["-Lp3", "-o", "pid=,lwp=,times=,comm="]),
        b"      3       3        1 leaf\n      3       9        2 worker\n"
    );
    assert_eq!(run(&["-Lp2", "-o", "comm="]), b"parent\n");
    assert_eq!(run(&["-L", "-C", "worker", "-o", "comm="]), b"worker\n");
    assert_eq!(run(&["-L", "-C", "leaf", "-o", "comm="]), b"leaf\n");
    let zombie = proc.process(1);
    fs::create_dir(zombie.join("task")).unwrap();
    fs::write(zombie.join("stat"), "1 (job) Z 0 1 1 0").unwrap();
    fs::write(zombie.join("cmdline"), b"").unwrap();
    assert_eq!(
        run(&["-Lp1", "-o", "pid=,lwp=,state=,args="]),
        b"      1       1 Z [job] <defunct>\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn shares_of_several_processors_fit_their_columns() {
    // The reference showed 402, 99, 999, 99.999, and 99.999 for a program with
    // four busy threads, and 100 for one at exactly that.
    let root = std::env::temp_dir().join(format!("ps-shares-{}", std::process::id()));
    let proc = Proc::new(&root);
    for (pid, ticks) in [(5, 20123), (6, 5000), (7, 4999)] {
        fs::create_dir_all(proc.process(pid)).unwrap();
        fs::write(
            proc.process(pid).join("stat"),
            format!("{pid} (job) R 1 5 5 0 -1 0 7 2 3 4 {ticks} 0 0 0 20 0 2 0 0 12288 2"),
        )
        .unwrap();
        fs::write(
            proc.process(pid).join("status"),
            "Uid: 1 2 3 4\nGid: 5 6 7 8\n",
        )
        .unwrap();
    }
    fs::write(proc.procfs().join("uptime"), "50 0").unwrap();
    fs::write(proc.procfs().join("meminfo"), "MemTotal: 100 kB\n").unwrap();
    let args = ["-q5,6,7", "--delimiter=|", "-opcpu=,c=,cp=,cuc=,cuu="];
    let args = args.iter().map(|a| a.as_bytes()).collect();
    let mut out = Vec::new();
    assert!(execute(&proc, 5, args, &settings(None, None), &mut out).unwrap());
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "402|99|999|99.999|99.999\n100|99|999|99.999|99.999\n99.9|99|999|99.980|99.980\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn formats_and_details() {
    let root = std::env::temp_dir().join(format!("ps-formats-{}", std::process::id()));
    let proc = Proc::new(&root);
    let dir = proc.process(5);
    fs::create_dir_all(dir.join("fd")).unwrap();
    fs::write(proc.procfs().join("uptime"), "50 0").unwrap();
    fs::write(proc.procfs().join("meminfo"), "MemTotal: 100 kB\n").unwrap();
    for pid in [5, 6] {
        let d = proc.process(pid);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("stat"),
            format!(
                "{pid} (job) R 1 5 5 0 -1 0 7 2 3 4 100 0 200 0 20 0 2 0 100 12288 2 0 4096 8192"
            ),
        )
        .unwrap();
        fs::write(
            d.join("status"),
            "Uid: 1 2 3 4\nGid: 5 6 7 8\nGroups: 6 9\nSigBlk: 0000000000000002\n",
        )
        .unwrap();
    }
    for tid in [8, 9] {
        let d = dir.join(format!("task/{tid}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("stat"),
            format!("{tid} (worker) R 1 5 5 0 -1 0 1 2 3 4 100 0 0 0 20 0 2 0 100 12288 2"),
        )
        .unwrap();
    }
    fs::write(dir.join("cmdline"), b"tool\0arg\0").unwrap();
    fs::write(dir.join("environ"), b"K=\xff\0X=Y\0").unwrap();
    fs::write(dir.join("io"), "read_bytes: 500\nsyscw: 4\n").unwrap();
    std::os::unix::fs::symlink("/gone", dir.join("fd/7")).unwrap();
    fs::write(dir.join("smaps"),"1000-2000 r-xp 0 00:00 1 /prog\nRss: 4 kB\nPss: 2 kB\nPrivate_Clean: 0 kB\nPrivate_Dirty: 0 kB\n2000-4000 rw-p 0 00:00 0 [heap]\nRss: 4 kB\nPss: 4 kB\nPrivate_Clean: 0 kB\nPrivate_Dirty: 4 kB\n").unwrap();
    std::os::unix::fs::symlink("/a\x1b\nb", proc.process(6).join("exe")).unwrap();
    fs::write(proc.process(6).join("environ"), b"K=\xff\x1b\n\0").unwrap();
    let cases: &[(&[&str], &[u8])] = &[
        (
            &["-m", "-Cjob", "--delimiter=|", "-opid=,tid="],
            b"5|-\n-|8\n-|9\n6|-\n",
        ),
        (
            &[
                "-p5",
                "--delimiter=|",
                "-ofsuid=,fsgid=,svuser=,sig_block=,flags=",
            ],
            b"4|8|3|0000000000000002|-\n",
        ),
        (
            &["-F", "-p", "99999999"],
            include_bytes!("../suite/golden/extra.out"),
        ),
        (
            &["-l", "-p", "99999999"],
            include_bytes!("../suite/golden/long.out"),
        ),
        (
            &["l", "-p", "99999999"],
            include_bytes!("../suite/golden/bsdlong.out"),
        ),
        (
            &["s", "-p", "99999999"],
            include_bytes!("../suite/golden/signals.out"),
        ),
        (
            &["v", "-p", "99999999"],
            include_bytes!("../suite/golden/virtual.out"),
        ),
        (
            &["X", "-p", "99999999"],
            include_bytes!("../suite/golden/registers.out"),
        ),
        (
            &["-lcy", "-p", "99999999"],
            include_bytes!("../suite/golden/scheduler.out"),
        ),
        (
            &["-O", "pri", "-p", "99999999"],
            include_bytes!("../suite/golden/preload.out"),
        ),
        (
            &["-T", "-p", "99999999"],
            include_bytes!("../suite/golden/spid.out"),
        ),
        (
            &["-fT", "-p", "99999999"],
            include_bytes!("../suite/golden/combined.out"),
        ),
        (
            &["-P", "-p", "99999999"],
            include_bytes!("../suite/golden/processor.out"),
        ),
        (
            &[
                "-o",
                "class,cls,pri,rtprio,sched,psr,maj_flt,min_flt,cp,cuc,cuu",
                "-p",
                "99999999",
            ],
            include_bytes!("../suite/golden/data.out"),
        ),
        (
            &["-D", "%Y", "-o", "lstart", "-p", "99999999"],
            include_bytes!("../suite/golden/date.out"),
        ),
        (
            &[
                "-o",
                "rbytes,rchars,rops,wbytes,wcbytes,wchars,wops",
                "-p",
                "99999999",
            ],
            include_bytes!("../suite/golden/io.out"),
        ),
        (
            &["-p6", "--delimiter=|", "-oexe=,environ="],
            b"/a??b|K=???\n",
        ),
        (&["-q6,5", "-opid="], b"      6\n      5\n"),
        (&["H", "-p5", "-otid="], b"      8\n      9\n"),
        (
            &["m", "-p5", "--delimiter=|", "-opid=,tid=,comm="],
            b"5|-|job\n-|8|-\n-|9|-\n",
        ),
        (
            &["-m", "-p5", "--delimiter=|", "-opid=,tid=,times="],
            b"5|-|1\n-|8|1\n-|9|1\n",
        ),
        (
            &["m", "-p5", "--delimiter=|", "-oblocked=,wops=,size=,fname="],
            b"-|-|8|job\n0000000000000002|4|-|-\n0000000000000002|4|-|-\n",
        ),
        (&["e", "-p5", "-oargs="], b"tool arg K=? X=Y\n"),
        (
            &[
                "-p5",
                "--delimiter=|",
                "-ofds=,rbytes=,wops=,size=,trs=,drs=,pss=,uss=,environ=",
            ],
            b"1|500|4|8|4|8|6|4|K=? X=Y\n",
        ),
        (
            &["-p5", "--delimiter=|", "-osuid=,fgid=,supgid=,oom=,stackp="],
            b"3|8|6,9|-|-\n",
        ),
        (
            &["S", "-p5", "--delimiter=|", "-omin_flt=,maj_flt=,times="],
            b"9|7|3\n",
        ),
        (&["-p5", "--signames", "-oblocked="], b"INT\n"),
        (
            &["-p5", "--date-format=literal", "--delimiter=|", "-olstart="],
            b"literal\n",
        ),
    ];
    let mut failed = Vec::new();
    for (args, expected) in cases {
        let mut output = vec![];
        let result = execute(
            &proc,
            5,
            args.iter().map(|a| a.as_bytes()).collect(),
            &settings(None, None),
            &mut output,
        );
        if result.ok() != Some(!args.contains(&"99999999")) || output != *expected {
            eprintln!("{args:?} {:?}", std::str::from_utf8(&output));
            failed.push(args);
        }
    }
    // No smaps. Subtract in bytes before rounding each size to KiB.
    for (bounds, expected) in [("4096 7681", "3|8\n"), ("0 0", "0|12\n")] {
        fs::write(
            proc.process(6).join("stat"),
            format!("6 (job) R 1 5 5 0 -1 0 7 2 3 4 100 0 200 0 20 0 2 0 100 12288 2 0 {bounds}"),
        )
        .unwrap();
        let mut output = Vec::new();
        assert!(execute(
            &proc,
            5,
            vec![b"-p6", b"--delimiter=|", b"-otrs=,drs="],
            &settings(None, None),
            &mut output
        )
        .unwrap());
        assert_eq!(output, expected.as_bytes());
    }
    fs::remove_dir_all(root).unwrap();
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn process_files() {
    let root = std::env::temp_dir().join(format!("ps-files-{}", std::process::id()));
    let proc = Proc::new(&root);
    fs::create_dir_all(&root).unwrap();
    for (pid, group) in [
        (5, "0::/system.slice/web.service"),
        (
            6,
            "2:cpu:/\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/a.service\n0::/",
        ),
        (7, "0::/user.slice/user-1000.slice/session-3.scope"),
        (8, "0::/lxc.payload.box/init.scope"),
        (9, "0::/"),
    ] {
        let dir = proc.process(pid);
        fs::create_dir_all(dir.join("ns")).unwrap();
        fs::create_dir_all(dir.join("attr")).unwrap();
        // 0x400140: a superuser's fork, and a flag that ps does not show.
        fs::write(
            dir.join("stat"),
            format!("{pid} (job) S 1 5 5 0 -1 4194624 0 0 0 0 0 0 0 0 20 0 1 0 150 0 2 0 0 0 255"),
        )
        .unwrap();
        fs::write(
            dir.join("status"),
            "Uid: 1 2 3 4\nGid: 5 6 7 8\nVmRSS:\t    1316 kB\n",
        )
        .unwrap();
        fs::write(dir.join("cgroup"), format!("{group}\n")).unwrap();
        fs::write(dir.join("wchan"), "poll_schedule_timeout").unwrap();
        fs::write(dir.join("oom_score_adj"), "-7\n").unwrap();
        fs::write(dir.join("loginuid"), "4294967295").unwrap();
        fs::write(dir.join("autogroup"), "/autogroup-12 nice -3\n").unwrap();
        fs::write(dir.join("attr/current"), "web (enforce)\n").unwrap();
        std::os::unix::fs::symlink("mnt:[4026531841]", dir.join("ns/mnt")).unwrap();
    }
    fs::write(proc.process(9).join("wchan"), "0").unwrap();
    fs::write(proc.procfs().join("uptime"), "50.99 0").unwrap();
    fs::write(proc.procfs().join("stat"), "cpu 0 0 0 0\nbtime 86399\n").unwrap();
    fs::write(proc.procfs().join("meminfo"), "MemTotal: 100 kB\n").unwrap();
    let run = |args: &[&str]| {
        let mut out = Vec::new();
        let args = args.iter().map(|a| a.as_bytes()).collect();
        let result = execute(&proc, 5, args, &settings(None, None), &mut out);
        result.map(|_| String::from_utf8(out).unwrap())
    };
    for (pid, expected) in [
        ("5", "web.service|-|system.slice|-|-|-\n"),
        (
            "6",
            "user@1000.service|a.service|user-1000.slice|-|1000|-\n",
        ),
        ("7", "session-3.scope|-|user-1000.slice|3|1000|-\n"),
        ("8", "-|-|-.slice|-|-|box\n"),
        ("9", "-|-|-.slice|-|-|-\n"),
    ] {
        let fields = "-ounit=,uunit=,slice=,lsession=,ouid=,lxc=";
        assert_eq!(
            run(&["-p", pid, "--delimiter=|", fields]).unwrap(),
            expected
        );
    }
    for (args, expected) in [
        (
            ["-p5", "-oflags=,rss=,wchan=,wchan:30="],
            "5  1316 poll_s poll_schedule_timeout\n",
        ),
        (
            ["-p9", "-owchan=,comm=,cgroup="],
            "-      job             -\n",
        ),
        (
            ["-p5", "-ooomadj=,luid=,ag_id=,ag_nice="],
            "   -7     -    12   -3\n",
        ),
        (
            ["-p5", "-olabel:14=,mntns=,netns="],
            "web (enforce)  4026531841          -\n",
        ),
        // A value wider than its column takes from the padding of the next.
        (
            ["-p5", "-orss:2=,pid=,mntns:3=,comm="],
            "1316     5 4026531841 job\n",
        ),
        (["-p9", "-ocgname="], "-\n"),
    ] {
        assert_eq!(run(&args).unwrap(), expected, "{args:?}");
    }
    // The kernel's boot time dates a start, without the uptime clock's drift.
    // 86399 s after the epoch and 1.5 s after boot.
    let start = Zone::load(std::env::var("TZ").ok().as_deref())
        .unwrap_or_else(|_| Zone::utc())
        .format(Timestamp::new(86400, 0).unwrap(), "%a %b %e %T %Y")
        .unwrap();
    assert_eq!(run(&["-p5", "-olstart="]).unwrap().trim(), start);
    for (args, message) in [
        (
            ["-onosuch", "-p5"],
            "unknown user-defined format specifier \"nosuch\"",
        ),
        (["-unosuch", "-p5"], "user name does not exist"),
        (["-Gnosuch", "-p5"], "group name does not exist"),
    ] {
        let error = run(&args).unwrap_err();
        assert_eq!(
            (error.kind(), error.to_string().as_str()),
            (io::ErrorKind::InvalidInput, message)
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn help_and_info() {
    let root = std::env::temp_dir().join(format!("ps-info-{}", std::process::id()));
    let proc = Proc::new(&root);
    fs::create_dir_all(proc.process(5)).unwrap();
    // 0x8841 is terminal 136,65.
    fs::write(proc.process(5).join("stat"), "5 (ps) R 1 5 5 34881").unwrap();
    fs::write(proc.process(5).join("status"), "Uid: 1 2 3 4\n").unwrap();
    let run = |args: &[&str], width| {
        let mut out = Vec::new();
        let args = args.iter().map(|a| a.as_bytes()).collect();
        let result = execute(&proc, 5, args, &settings(width, None), &mut out);
        result.map(|_| String::from_utf8(out).unwrap())
    };
    let info = run(&["--info"], Some(80)).unwrap();
    let page = proc.page();
    assert!(info.ends_with(&format!(
        "\nscreen_cols=80 screen_rows=24\nEUID=2 TTY=136,65 page_size={page}\n"
    )));
    for other in ["-e", "--rows=9"] {
        assert!(run(&["--info", other], None).is_err());
    }
    let mut out = Vec::new();
    execute(
        &proc,
        5,
        vec![b"--info"],
        &settings(None, Some(50)),
        &mut out,
    )
    .unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("screen_rows=50\n"), "{out}");
    let part = |name: &str| run(&["--help", name], None).unwrap();
    for (name, own) in [
        ("simple", "--deselect"),
        ("list", "--ppid"),
        ("output", "--signames"),
        ("threads", "NLWP"),
        ("misc", "--sort"),
    ] {
        let text = part(name);
        assert_eq!(text, part(&name[..1]));
        assert!(text.contains(own) && text.lines().all(|line| line.len() < 80));
        assert!(part("all").contains(text.lines().nth(4).unwrap()));
    }
    assert_eq!(part("sim"), format!("{}\n", help::USAGE));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn lines_as_long_as_the_columns_need() {
    let read = |list: &[u8], width| {
        Options::read(&[list], &settings(width, None), &Proc::new("/")).unwrap()
    };
    // The rooms that the reference left for the last column of pid,FIELD.
    for (field, width, room) in [
        ("user", 9, 10),
        ("user", 15, 22),
        ("user", 16, 8),
        ("args", 10, 12),
        ("args", 11, 3),
        ("args:9", 11, 3),
        ("wchan", 13, 18),
        ("wchan", 14, 6),
        ("user:3", 11, 3),
    ] {
        let list = format!("-opid,{field}");
        let opt = read(list.as_bytes(), Some(width));
        assert_eq!(opt.width, Some(room + 8), "{field} {width}");
    }
    for (width, digits) in [(None, 16), (Some(23), 9), (Some(24), 16)] {
        let opt = read(b"-opid,blocked", width);
        assert_eq!(opt.columns[1].mask, digits);
    }
}

/// The arguments, the environment, and what ps prints.
type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);

/// What ps prints about the processes of a small system: a shell on pts/0 that leads its
/// session, with a child whose words are odd, and a service of another user.
fn listing(name: &str, cases: &[Case]) {
    let root = std::env::temp_dir().join(format!("ps-{name}-{}", std::process::id()));
    let proc = Proc::new(&root);
    for (pid, comm, session, tty, uid, nice) in [
        (5, "sh", 5, 34816, 0, 0),
        (6, "na\u{ef}ve \u{6f22}\n", 5, 34816, 0, 0),
        (7, "httpd", 7, 0, 1, 3),
    ] {
        fs::create_dir_all(proc.process(pid)).unwrap();
        let priority = 20 + nice;
        fs::write(
            proc.process(pid).join("stat"),
            format!("{pid} ({comm}) S 1 {pid} {session} {tty} 5 0 0 0 0 0 100 0 0 0 {priority} {nice} 1 0 0 2048 2"),
        )
        .unwrap();
        fs::write(
            proc.process(pid).join("status"),
            format!("Uid: {uid} {uid} {uid} {uid}\nGid: 5 6 7 8\n"),
        )
        .unwrap();
        fs::write(
            proc.process(pid).join("cmdline"),
            format!("/bin/{comm}\0-x\0"),
        )
        .unwrap();
    }
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(
        root.join("etc/passwd"),
        "root:x:0:0::/:/bin/sh\nbin:x:1:1::/:/bin/sh\n",
    )
    .unwrap();
    fs::write(proc.procfs().join("uptime"), "50 0").unwrap();
    fs::write(proc.procfs().join("stat"), "btime 8640000\n").unwrap();
    fs::write(proc.procfs().join("meminfo"), "MemTotal: 100 kB\n").unwrap();
    for &(args, variables, expected) in cases {
        let get = |name: &str| {
            let own = variables.iter().find(|(key, _)| *key == name);
            own.map(|(_, value)| value.as_bytes().to_vec())
        };
        let settings = Settings {
            charset: Charset::named(|name| get(name).or(Some(b"C.UTF-8".to_vec()))),
            format: get("PS_FORMAT"),
            personality: Personality::named(get),
            ..settings(None, None)
        };
        let words = args.iter().map(|a| a.as_bytes()).collect();
        let mut out = Vec::new();
        let result = execute(&proc, 5, words, &settings, &mut out);
        let shown = match result {
            Ok(_) => String::from_utf8(out).unwrap(),
            Err(e) => e.to_string(),
        };
        assert_eq!(shown, expected, "{args:?} {variables:?}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_dash_before_options_of_bsd() {
    listing(
        "dashes",
        &[
            (&["-axf", "-opid="], &[], "      7\n      6\n      5\n"),
            (&["-axf", "-o", "pid="], &[], "      7\n      6\n      5\n"),
            (&["-ec", "-p5", "-opid="], &[], "      5\n"),
            (&["-Af", "-opid="], &[], "conflicting format options"),
            // Users in the order of their names, and the most urgent first.
            (&["-ax", "--sort=user", "-opid="], &[], "      7\n      5\n      6\n"),
            (&["-ax", "--sort=pri", "-opid="], &[], "      5\n      6\n      7\n"),
            (&["-axw", "--sort=-pid", "-opid="], &[], "      7\n      6\n      5\n"),
            (&["-x", "-opid="], &[], "      5\n      6\n"),
            (&["-p5", "-u"], &[], "USER         PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND\nroot           5  2.0  8.0      2     8 pts/0    Ss+   1970   0:01 /bin/sh -x\n"),
            (&["-x", "p5"], &[], "must set personality to get -x option"),
            (&["-X", "nosuch"], &[], "unsupported SysV option"),
            (&["-unosuch"], &[], "user name does not exist"),
            (&["5", "-f"], &[], "process ID list syntax error"),
            (&["-p0"], &[], "process ID out of range"),
            (&["-p"], &[], "list of process IDs must follow -p"),
            (&["-tnosuch"], &[], "TTY could not be found"),
        ],
    );
}

#[test]
fn text_of_other_languages() {
    listing(
        "text",
        &[
            (&["-p6", "-oargs="], &[], "/bin/na\u{ef}ve \u{6f22}  -x\n"),
            (
                &["-p6", "-oargs=,pid="],
                &[],
                "/bin/na\u{ef}ve \u{6f22}  -x                 6\n",
            ),
            (&["-p6", "-ocomm:7=,pid="], &[], "na\u{ef}ve         6\n"),
            (
                &["-p6", "-ocomm=,pid="],
                &[],
                "na\u{ef}ve \u{6f22}?             6\n",
            ),
            (
                &["-p6", "-oargs="],
                &[("LC_ALL", "C")],
                "/bin/na??ve ???  -x\n",
            ),
            (&["-p6", "-ocomm="], &[("LC_ALL", "C")], "na??ve ???.\n"),
        ],
    );
}

#[test]
fn formats_of_the_environment_and_of_aix() {
    let short = &[("PS_FORMAT", "pid,comm=")][..];
    listing(
        "aix",
        &[
            (&["-p5"], short, "    PID \n      5 sh\n"),
            (
                &["p", "5"],
                &[("PS_FORMAT", "DefBSD")],
                "    PID TTY      STAT   TIME COMMAND\n      5 pts/0    Ss+    0:01 /bin/sh -x\n",
            ),
            (&["-p5", "-opid="], short, "      5\n"),
            (
                &["-p5"],
                &[("PS_FORMAT", "nosuch")],
                "    PID TTY          TIME CMD\n      5 pts/0    00:00:01 sh\n",
            ),
            (
                &["-p5", "-o", "%p  %c "],
                &[],
                "    PID  COMMAND         \n      5  sh              \n",
            ),
            (
                &["-p5", "-o%n%y", "-opid="],
                &[],
                " NI TTY            \n  0 pts/0         5\n",
            ),
            (&["-p5", "-o%p,%c"], &[], "improper AIX field descriptor"),
            (&["-p5", "-o%p%"], &[], "missing AIX field descriptor"),
            (&["-p5", "-o%q"], &[], "unknown AIX field descriptor"),
        ],
    );
}

#[test]
fn personalities() {
    let of = |name| [("PS_PERSONALITY", name)];
    listing(
        "personality",
        &[
            (&["-l", "-p7"], &of("IRIX"), "F S   UID     PID    PPID  C PRI  NI P    SZ:RSS  WCHAN  TTY          TIME CMD\n- S     1       7       1  2  23   3 *     0:8    -      ?        00:00:01 httpd\n"),
            (&["-f", "-p7"], &of("linux"), "USER         PID    PPID  C STIME TTY          TIME CMD\nbin            7       1  2  1970 ?        00:00:01 /bin/httpd -x\n"),
            (&["-j", "-p5"], &of("s390"), "    PID     SID    PGRP TTY          TIME COMMAND\n      5       5       5 pts/0    00:00:01 /bin/sh -x\n"),
            (&["-x", "-p5"], &of("hpux"), "    PID TTY          TIME CMD\n      5 pts/0    00:00:01 /bin/sh -x\n"),
            // Without a g, SunOS leaves out the leaders of sessions.
            (&["ax", "-opid="], &of("sunos4"), "      6\n"),
            (&["agx", "-opid="], &of("sunos4"), "      5\n      6\n      7\n"),
            (&["-j", "h", "-p5"], &of("bsd"), "USER         PID    PPID    PGID    SESS JOBC STAT TT           TIME COMMAND\nroot           5       1       5       5    - Ss+  pts/0    00:00:01 /bin/sh -x\n"),
            (&["-j", "-p5"], &[("PS_PERSONALITY", "390"), ("_XPG", "1")], "    PID    PGID     SID TTY          TIME CMD\n      5       5       5 pts/0    00:00:01 sh\n"),
        ],
    );
}
