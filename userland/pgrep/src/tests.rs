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
        assert_eq!(lasting(&proc, 43, true).unwrap().is_some(), expected, "{state}");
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
