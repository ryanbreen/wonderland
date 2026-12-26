use super::*;

fn check(proc: &Proc, name: &str, args: &[&OsStr]) -> io::Result<bool> {
    let words: Vec<_> = args.iter().map(OsString::from).collect();
    let (parsed, sig) = parse_args(name, &words).map_err(|_| syntax("parse"))?;
    select::run(proc, name, parsed, sig)
}

#[test]
fn environment_matches_whole_entries_and_preserves_bytes() {
    let (proc, _) = fixture("env", "worker");
    let path = proc.process(42).join("environ");
    fs::write(&path, b"X=one\0XY=two\0RAW=\xff=3\0").unwrap();
    let matches = |value: &[u8]| {
        check(
            &proc,
            "pgrep",
            &[
                "--quiet".as_ref(),
                "--env".as_ref(),
                OsStr::from_bytes(value),
            ],
        )
        .unwrap()
    };
    assert!(matches(b"Y,RAW=\xff=3"));
    assert!(matches(b"X"));
    assert!(!matches(b"X=on"));
    assert!(!matches(b"RA"));
    fs::remove_file(path).unwrap();
    assert!(!matches(b"X"));
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// Text that ends in the middle of ROLE=production after 128 KiB, where Debian's pgrep -f
/// stops too, and text that no program can be given.
#[test]
fn a_long_text_counts_to_its_end() {
    let (proc, _) = fixture("long", "worker");
    let text = |size: usize, end: &str| {
        let start = size - 1 - "ROLE=prod".len();
        [&vec![b'x'; start], &b"\0"[..], end.as_bytes()].concat()
    };
    let limit = (128 << 10) - 1;
    let dir = proc.process(42);
    let found = |args: [&str; 2]| {
        let words = ["--quiet", args[0], args[1]].map(OsStr::new);
        check(&proc, "pgrep", &words).unwrap()
    };
    let cases = [
        (
            "environ",
            "--env",
            ["ROLE=prod", "ROLE=production", "LATER"],
        ),
        ("cmdline", "-f", ["ROLE=prod$", "ROLE=production", "LATER"]),
    ];
    for (file, option, words) in cases {
        for (size, seen) in [(limit, true), (6 << 20, false)] {
            fs::write(dir.join(file), text(size, "ROLE=production\0LATER=1\0")).unwrap();
            let results = words.map(|word| found([option, word]));
            assert_eq!(results, [false, seen, seen], "{file} {size}");
        }
    }
    // Nobody knows either whether it is one without the variable.
    let words = ["--quiet", "-v", "--env", "LATER"].map(OsStr::new);
    assert!(!check(&proc, "pgrep", &words).unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// The mask of proc_pid_stat(5) ends with signal 31, and only Linux and Breenix have the
/// other one.
#[test]
fn a_handler_for_a_real_time_signal_counts() {
    let (proc, _) = fixture("handler", "worker");
    let dir = proc.process(42);
    let stat = format!("42 (worker) S 7 {}{}", "0 ".repeat(29), 1 << 14);
    fs::write(dir.join("stat"), stat).unwrap();
    let handles = |signal| {
        let words = ["--quiet", "-H"].map(OsString::from);
        let (parsed, _) = parse_args("pgrep", &words).unwrap();
        select::run(&proc, "pgrep", parsed, signal).unwrap()
    };
    assert_eq!([15, 34, 64, 0].map(handles), [true, false, false, false]);
    fs::write(dir.join("status"), "SigCgt:\t8000000200000000\n").unwrap();
    assert_eq!([15, 34, 64, 0].map(handles), [false, true, true, false]);
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// cgroups(7): a cgroup v2 membership is the "0::PATH" line of
// /proc/PID/cgroup. A process without that file (Breenix, or one that has
// gone) matches no name, as the pinned reference's --cgroup=test does.
#[test]
fn cgroup_matches_the_v2_path_only() {
    let (proc, _) = fixture("cgroup", "worker");
    let matches = |names: &str| {
        check(
            &proc,
            "pgrep",
            &["--quiet".as_ref(), "--cgroup".as_ref(), names.as_ref()],
        )
        .unwrap()
    };
    assert!(!matches("/"));
    let path = proc.process(42).join("cgroup");
    fs::write(&path, "1:cpu:/legacy\n0::/jobs/a\n").unwrap();
    assert!(matches("/x,/jobs/a"));
    assert!(!matches("/jobs"));
    assert!(!matches("/legacy"));
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn thread_selection_uses_own_stat_and_group_cmdline() {
    let (proc, _) = fixture("threads", "worker");
    let task = proc.process(42).join("task/88");
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join("stat"), "88 (helper) R 7 0 0 0").unwrap();
    fs::write(proc.process(42).join("cmdline"), b"work\0now\0").unwrap();
    for args in [["-wx", "helper"], ["-wfx", "work now"]] {
        assert!(check(
            &proc,
            "pgrep",
            &["--quiet".as_ref(), args[0].as_ref(), args[1].as_ref()]
        )
        .unwrap());
    }
    assert!(!check(&proc, "pidwait", &["-wx".as_ref(), "absent".as_ref()]).unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// procps 4.0.4 goes by the IDs and the namespaces of each thread, which unshare(2) and
// setresuid(2) change for one alone.
#[test]
fn a_thread_can_differ_from_its_process() {
    use std::os::unix::fs::symlink;
    let (proc, _) = fixture("apart", "worker");
    let process = proc.process(42);
    for (place, id, space) in [
        (process.clone(), 42, 7),
        (process.join("task/42"), 42, 7),
        (process.join("task/88"), 88, 8),
    ] {
        fs::create_dir_all(place.join("ns")).unwrap();
        fs::write(place.join("stat"), format!("{id} (worker) S 7 0 0 0")).unwrap();
        let status = format!("Uid:\t{id}\t{id}\t{id}\t{id}\nGid:\t{id}\t{id}\t{id}\t{id}\n");
        fs::write(place.join("status"), status).unwrap();
        fs::write(place.join("cgroup"), format!("0::/{id}\n")).unwrap();
        symlink(format!("net:[{space}]"), place.join("ns/net")).unwrap();
    }
    fs::create_dir_all(proc.process(41).join("ns")).unwrap();
    symlink("net:[8]", proc.process(41).join("ns/net")).unwrap();
    for (args, whole, threads) in [
        (&["--ns=41", "--nslist=net"][..], false, true),
        (&["--ns=42", "--nslist=net"], true, true),
        (&["-u88"], false, true),
        (&["-U88"], false, true),
        (&["-G88"], false, true),
        (&["--cgroup=/88"], false, true),
        (&["--ns=41", "--nslist=net", "-u42"], false, false),
    ] {
        for (more, expected) in [("--quiet", whole), ("-w", threads)] {
            let words = [&["--quiet", more, "worker"][..], args].concat();
            let words: Vec<_> = words.into_iter().map(OsStr::new).collect();
            assert_eq!(
                check(&proc, "pgrep", &words).unwrap(),
                expected,
                "{words:?}"
            );
        }
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// killall -g -w cannot wait for itself, or for a shell that waits for it.
#[test]
fn a_group_without_others_is_over() {
    let (proc, _) = fixture("own", "killall");
    let set = |pid: u32, state: char, parent: u32, group: u32| {
        fs::create_dir_all(proc.process(pid)).unwrap();
        let stat = format!("{pid} (x) {state} {parent} {group} 0 0");
        fs::write(proc.process(pid).join("stat"), stat).unwrap();
    };
    set(7, 'S', 1, 7);
    set(42, 'S', 7, 7);
    set(43, 'S', 7, 7);
    assert!(others(&proc, 7, 42).unwrap());
    // Nobody has collected it.
    set(43, 'Z', 7, 7);
    assert!(!others(&proc, 7, 42).unwrap());
    // Its first thread has ended, and then the other one too.
    for (state, expected) in [('S', true), ('Z', false)] {
        for (id, state) in [(43, 'Z'), (44, state)] {
            let task = proc.process(43).join(format!("task/{id}"));
            fs::create_dir_all(&task).unwrap();
            fs::write(task.join("stat"), format!("{id} (x) {state} 7 7 0 0")).unwrap();
        }
        assert_eq!(others(&proc, 7, 42).unwrap(), expected, "{state}");
        assert_eq!(
            lasting(&proc, 43, true).unwrap().is_some(),
            expected,
            "{state}"
        );
    }
    // kill(2) tells of another group.
    assert!(others(&proc, 8, 42).unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn locked_pidfile_is_required() {
    let (proc, _) = fixture("locked", "worker");
    let file = proc.procfs().parent().unwrap().join("worker.pid");
    fs::write(&file, b"42\n").unwrap();
    let run = || {
        check(
            &proc,
            "pgrep",
            &["--quiet".as_ref(), "-LF".as_ref(), file.as_os_str()],
        )
    };
    assert_eq!(run().unwrap_err().to_string(), "pidfile not valid");
    let holder = fs::File::open(&file).unwrap();
    holder.try_lock_shared().unwrap();
    assert_eq!(run().unwrap_err().to_string(), "pidfile not valid");
    holder.unlock().unwrap();
    holder.try_lock().unwrap();
    assert!(run().unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// The file of PostgreSQL has its ID first, and then its folder, times, and port.
#[test]
fn a_pidfile_starts_with_its_id() {
    let (proc, _) = fixture("daemon", "worker");
    let file = proc.procfs().parent().unwrap().join("postmaster.pid");
    let run = |text: &str| {
        fs::write(&file, text).unwrap();
        let args = ["--quiet".as_ref(), "-F".as_ref(), file.as_os_str()];
        check(&proc, "pgrep", &args)
    };
    assert!(run("42\n/var/lib/data\n1766650000\n5432\n").unwrap());
    assert!(run("42x\n").is_err());
    assert!(run("/var/lib/data\n42\n").is_err());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn queue_takes_a_signed_int_before_selection() {
    let (proc, _) = fixture("queue", "worker");
    let run = |value: &str| {
        check(
            &proc,
            "pkill",
            &["-q".as_ref(), value.as_ref(), "absent".as_ref()],
        )
    };
    assert!(!run("-42").unwrap());
    assert!(run("2147483648").is_err());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// procps 4.0.4: -f sees "[NAME]" where there is no command line, and a zombie's ends in
// " <defunct>".
#[test]
fn full_match_sees_the_name_of_a_process_without_arguments() {
    let (proc, _) = fixture("bracketed", "worker");
    let run = |pattern: &str| {
        check(
            &proc,
            "pgrep",
            &["--quiet".as_ref(), "-f".as_ref(), pattern.as_ref()],
        )
    };
    assert!(run(r"^\[worker\]$").unwrap());
    assert!(!run("^$").unwrap());
    let stat = proc.process(42).join("stat");
    let row = fs::read_to_string(&stat).unwrap().replace(") S ", ") Z ");
    fs::write(stat, row).unwrap();
    assert!(run(r"^\[worker\] <defunct>$").unwrap());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

#[test]
fn an_unreadable_namespace_is_neither_the_same_nor_another() {
    use std::os::unix::fs::symlink;
    let (proc, _) = fixture("space", "worker");
    // namespaces(7). 41 has no other file, so that nothing selects it.
    for pid in [41, 42] {
        fs::create_dir_all(proc.process(pid).join("ns")).unwrap();
    }
    symlink("net:[7]", proc.process(41).join("ns/net")).unwrap();
    let own = proc.process(42).join("ns/net");
    for (space, same, other) in [
        (None, false, false),
        (Some("net:[7]"), true, false),
        (Some("net:[8]"), false, true),
    ] {
        let _ = fs::remove_file(&own);
        if let Some(space) = space {
            symlink(space, &own).unwrap();
        }
        let words = ["--quiet", "--ns=41", "--nslist=net", "worker", "--inverse"].map(OsStr::new);
        assert_eq!(
            check(&proc, "pgrep", &words[..4]).unwrap(),
            same,
            "{space:?}"
        );
        assert_eq!(check(&proc, "pgrep", &words).unwrap(), other, "{space:?}");
    }
    let words = ["--quiet", "--ns=40", "worker"].map(OsStr::new);
    assert!(check(&proc, "pgrep", &words).is_err());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// The processes 41 and 42, which differ in everything that a selector looks at.
fn two(case: &str) -> Proc {
    use std::os::unix::fs::symlink;
    let (proc, _) = fixture(case, "worker");
    let root = proc.procfs().parent().unwrap().to_path_buf();
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(root.join("etc/passwd"), "root:x:0:0::/:/bin/sh\n").unwrap();
    fs::write(root.join("etc/group"), "root:x:0:\n").unwrap();
    fs::write(proc.procfs().join("uptime"), "1.15 0.00\n").unwrap();
    for (pid, state, start) in [(41, 'S', 15), (42, 'T', 115)] {
        let dir = proc.process(pid);
        fs::create_dir_all(dir.join("ns")).unwrap();
        let stat = format!(
            "{pid} (worker) {state} {pid} {pid} {pid} {} {}{start}",
            pid << 8,
            "0 ".repeat(14)
        );
        fs::write(dir.join("stat"), stat).unwrap();
        let ids = format!("Uid:\t{pid}\t{pid}\t0\t0\nGid:\t{pid}\t{pid}\t0\t0\n");
        fs::write(dir.join("status"), ids).unwrap();
        fs::write(dir.join("cgroup"), format!("0::/{pid}\n")).unwrap();
        fs::write(dir.join("environ"), format!("ID={pid}\0")).unwrap();
        fs::write(root.join(format!("{pid}.pid")), format!("{pid}\n")).unwrap();
        for name in ["ipc", "mnt", "net", "pid", "user", "uts", "cgroup", "time"] {
            symlink(format!("{name}:[{pid}]"), dir.join("ns").join(name)).unwrap();
        }
    }
    proc
}

/// Whether these options select 41, and whether they select 42.
fn chosen(proc: &Proc, args: &[&str]) -> [bool; 2] {
    ["41", "42"].map(|pid| {
        let words = [&["--quiet", "-f", "worker"][..], args].concat();
        let words: Vec<_> = words.into_iter().map(OsStr::new).collect();
        // The other one is not there meanwhile.
        let other = proc.process(if pid == "41" { 42 } else { 41 }).join("stat");
        let hidden = other.with_extension("away");
        fs::rename(&other, &hidden).unwrap();
        let found = check(proc, "pgrep", &words).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        fs::rename(&hidden, &other).unwrap();
        found
    })
}

// procps 4.0.4 forgets the first list when it reads the second.
#[test]
fn the_last_of_a_selector_counts() {
    let proc = two("twice");
    let root = proc.procfs().parent().unwrap().to_path_buf();
    let file = |name: &str| root.join(name).to_str().unwrap().to_owned();
    let terminal = |pid: u32| bu_proc::terminal(pid << 8);
    let [first, second] = [file("41.pid"), file("42.pid")];
    let [tty, other_tty] = [terminal(41), terminal(42)];
    assert_ne!(tty, other_tty);
    let missing = file("none.pid");
    for (option, a, b) in [
        ("-u", "41", "42"),
        ("-U", "41", "42"),
        ("-G", "41", "42"),
        ("-g", "41", "42"),
        ("-s", "41", "42"),
        ("-P", "41", "42"),
        ("-p", "41", "42"),
        ("-r", "S", "T"),
        ("-t", &tty, &other_tty),
        ("-F", &first, &second),
        ("--cgroup", "/41", "/42"),
        ("--env", "ID=41", "ID=42"),
        ("--ns", "41", "42"),
    ] {
        assert_eq!(
            chosen(&proc, &[option, a, option, b]),
            [false, true],
            "{option}"
        );
        assert_eq!(
            chosen(&proc, &[option, b, option, a]),
            [true, false],
            "{option}"
        );
        if option != "-F" && option != "--ns" {
            let both = format!("{a},{b}");
            assert_eq!(chosen(&proc, &[option, &both]), [true, true], "{option}");
        }
    }
    // The file that does not count is not read.
    assert_eq!(
        chosen(&proc, &["-F", &missing, "-F", &second]),
        [false, true]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_empty_word_in_a_list_is_passed_over() {
    let proc = two("empty");
    for option in ["-u", "-U", "-G", "-g", "-s", "-P", "-p"] {
        for list in ["42,", ",42", "42,,42"] {
            assert_eq!(
                chosen(&proc, &[option, list]),
                [false, true],
                "{option} {list}"
            );
        }
    }
    assert_eq!(chosen(&proc, &["--cgroup", "/42,"]), [false, true]);
    let error = |args: [&str; 2]| {
        let e = check(&proc, "pkill", &args.map(OsStr::new)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{args:?}");
        e.to_string()
    };
    // It must not stand for every process, or for root as in procps 4.0.4.
    for (option, message) in [
        ("-u", "-u names no user"),
        ("-U", "-U names no user"),
        ("-G", "-G names no group"),
        ("-g", "-g names no process group"),
        ("-s", "-s names no session"),
        ("-P", "-P names no process"),
        ("-p", "-p names no process"),
        ("-t", "-t names no terminal"),
        ("-r", "-r names no process state"),
        ("--cgroup", "--cgroup names no cgroup"),
    ] {
        assert_eq!(error([option, ""]), message);
        assert_eq!(error([option, ","]), message);
    }
    for option in ["-u", "-U", "-G", "-P", "-g", "-s"] {
        assert_eq!(
            error([option, "99999999999"]),
            "number too large: 99999999999"
        );
    }
    assert_eq!(error(["-P", "x"]), "not a number: x");
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

/// 41 is a second old, and 42 started within this tick.
#[test]
fn ages_and_states_are_read_as_the_original_does() {
    let proc = two("ages");
    for (args, expected) in [
        (["-O", "0"], [true, true]),
        (["-O", "0.9"], [true, true]),
        (["-O", "1"], [true, false]),
        (["-O", "1.5"], [true, false]),
        (["-O", " +1"], [true, false]),
        (["-O", "2"], [false, false]),
        (["-O", "99999999999"], [false, false]),
        (["-r", "ST"], [true, true]),
        (["-r", "S,T,"], [true, true]),
        (["-r", "SX"], [true, false]),
        (["-r", "s"], [false, false]),
    ] {
        assert_eq!(chosen(&proc, &args), expected, "{args:?}");
    }
    assert_eq!(chosen(&proc, &["-O", "9", "-O", "0"]), [true, true]);
    for word in ["", "x", "-1", "5m", "1e3", "0x1", ".", "1.x"] {
        let e = check(&proc, "pkill", &["-O", word].map(OsStr::new)).unwrap_err();
        assert_eq!(e.to_string(), format!("invalid age: {word}"));
    }
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

// procps 4.0.4 on Linux: unshare --user and --uts change nothing for --ns alone.
#[test]
fn usual_namespaces_leave_out_user_and_uts() {
    use std::os::unix::fs::symlink;
    let proc = two("usual");
    // Linux before 5.6 has no time namespaces. This process stands for the kernel.
    let own = proc.process(std::process::id()).join("ns");
    fs::create_dir_all(&own).unwrap();
    symlink("cgroup:[1]", own.join("cgroup")).unwrap();
    symlink("time:[1]", own.join("time")).unwrap();
    for name in ["ipc", "mnt", "net", "pid", "user", "uts", "cgroup", "time"] {
        // 42 is in the namespaces of 41, except for this one.
        for each in ["ipc", "mnt", "net", "pid", "user", "uts", "cgroup", "time"] {
            let link = proc.process(42).join("ns").join(each);
            fs::remove_file(&link).unwrap();
            let id = if each == name { 42 } else { 41 };
            symlink(format!("{each}:[{id}]"), &link).unwrap();
        }
        let same = matches!(name, "user" | "uts");
        assert_eq!(chosen(&proc, &["--ns", "41"]), [true, same], "{name}");
        let others = ["net", "uts"].contains(&name);
        let named = chosen(&proc, &["--ns", "41", "--nslist", "net,uts"]);
        assert_eq!(named, [true, !others], "{name}");
    }
    fs::remove_file(own.join("time")).unwrap();
    for pid in [41, 42] {
        fs::remove_file(proc.process(pid).join("ns/time")).unwrap();
    }
    assert_eq!(chosen(&proc, &["--ns", "41"]), [true, true]);
    let words = ["--ns", "41", "--nslist", "time"].map(OsStr::new);
    assert!(check(&proc, "pgrep", &words).is_err());
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}
