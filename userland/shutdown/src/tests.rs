use super::*;
#[test]
fn countdown() {
    assert_eq!(minutes(b"now", 30), Some(0));
    assert_eq!(minutes(b"+5", 30), Some(5));
    assert_eq!(minutes(b"+1:01", 30), Some(61));
    assert_eq!(minutes(b"0:02", 1439), Some(3));
    assert_eq!(minutes(b"5", 30), Some(5));
    assert_eq!(minutes(b"+0:5", 30), Some(5));
    assert_eq!(minutes(b"1:5", 60), Some(5));
    for bad in [
        b"24:00".as_slice(),
        b"+2:60",
        b"+",
        b"5:",
        b":5",
        b"+99999999999999999999999",
    ] {
        assert_eq!(minutes(bad, 0), None);
    }
}
#[test]
fn action_and_warning_only() {
    let parse = |s: &str| Options::parse(s.split_whitespace().map(OsString::from)).unwrap();
    assert_eq!(parse("-r +5").stop(), Some(Stop::Restart));
    assert_eq!(parse("-hP now").stop(), Some(Stop::PowerOff));
    assert_eq!(parse("-hH now").stop(), Some(Stop::Halt));
    assert_eq!(parse("-h now").stop(), Some(Stop::Down));
    assert_eq!(parse("now").stop(), Some(Stop::Maintenance));
    assert_eq!(parse("-kr now").stop(), None);
    assert_eq!(parse("-c").stop(), None);
}

#[test]
fn cancellation_leaves_nothing_behind() {
    let (mut system, _) = system("cancel", || Ok(()));
    let base = system.dir.clone();
    let [socket, block, pid] = ["cancel", "nologin", "pid"].map(|name| base.join(name));
    system.pid = Some(pid.clone());
    // A warning is cancelled like the rest, and keeps users out until then.
    let opts = Options::parse(
        ["-kr", "+5", "back", "at nine"]
            .into_iter()
            .map(OsString::from),
    )
    .unwrap();
    let (sent, answer) = std::sync::mpsc::channel();
    system.broadcast = Box::new(move |_, left| {
        assert_eq!(left, 5);
        let text = std::fs::read_to_string(&block).unwrap();
        assert!(text.starts_with("\rThe system is going down on "));
        assert!(text.ends_with("\n\r\nback at nine \r\n"), "{text:?}");
        let id = std::fs::read_to_string(&pid).unwrap();
        assert_eq!(id, format!("{}\n", std::process::id()));
        assert_eq!(lock(&base).unwrap_err().to_string(), "already running.");
        let mut peer = UnixStream::connect(&socket).unwrap();
        let (sent, base) = (sent.clone(), base.clone());
        let files = [&socket, &block, &pid].map(PathBuf::clone);
        std::thread::spawn(move || {
            let mut ack = [0];
            std::io::Read::read_exact(&mut peer, &mut ack).unwrap();
            // The next shutdown can start as soon as the answer is there.
            let next = lock(&base).is_ok();
            let left = files.iter().any(|file| file.exists());
            sent.send((ack, next, left)).unwrap();
        });
    });
    opts.run(&mut system).unwrap();
    assert_eq!(answer.recv().unwrap(), (*b"1", true, false));
    std::fs::remove_dir_all(&system.dir).unwrap();
}

/// The countdown fails here because it cannot make the file that keeps users out.
#[test]
fn a_shutdown_that_was_planned_and_fails_says_so() {
    let opts = Options::parse(["-r", "+5"].into_iter().map(OsString::from)).unwrap();
    let watched = |name: &str, ready| {
        let (mut system, _) = system(name, ready);
        system.broadcast = Box::new(|_, _| ());
        system.nologin = system.dir.join("none/nologin");
        let pid = system.dir.join("pid");
        system.pid = Some(pid.clone());
        let (sent, told) = std::sync::mpsc::channel();
        let base = system.dir.clone();
        system.failed = Box::new(move |opts, why| {
            // What shutdown -c and the next shutdown find.
            let left = pid.exists() || base.join("cancel").exists();
            let text = String::from_utf8(opts.failure(why)).unwrap();
            sent.send((left, lock(&base).is_ok(), text)).unwrap();
        });
        (system, told)
    };
    let (mut fails, told) = watched("fails", || Ok(()));
    assert!(opts.count_down(&mut fails).is_err());
    let (left, next, text) = told.try_recv().unwrap();
    assert_eq!((left, next), (false, true));
    assert!(text.starts_with("\r\nBroadcast message from "));
    assert!(text.ends_with("):\r\n\r\n\rThe shutdown failed: No such file or directory\r\n"), "{text:?}");
    // Before it counts, its caller says why.
    let (mut refused, told) = watched("refused", || Err(io::Error::other("no init")));
    assert!(opts.count_down(&mut refused).is_err());
    assert!(told.try_recv().is_err());
    std::fs::remove_dir_all(fails.dir).unwrap();
}

/// A process of another program that is called shutdown, as the kernel names it after its
/// file, and a system whose file for the countdown has its ID.
#[cfg(target_os = "linux")]
fn other(name: &str) -> (std::process::Child, System, std::sync::mpsc::Receiver<u32>) {
    let (mut system, told) = system(name, || Ok(()));
    std::fs::create_dir(&system.dir).unwrap();
    let program = system.dir.join("shutdown");
    std::os::unix::fs::symlink("/bin/sleep", &program).unwrap();
    let mut sleep = std::process::Command::new(program);
    std::os::unix::process::CommandExt::arg0(&mut sleep, "sleep");
    let other = sleep.arg("60").spawn().unwrap();
    let pid = system.dir.join("pid");
    std::fs::write(&pid, format!("{}\n", other.id())).unwrap();
    system.pid = Some(pid);
    (other, system, told)
}

#[cfg(target_os = "linux")]
fn result(words: &str, system: &mut System) -> Result<(), String> {
    Options::parse(words.split_whitespace().map(OsString::from))
        .unwrap()
        .run(system)
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
#[test]
fn a_countdown_of_another_program_stays() {
    let (mut other, mut system, told) = other("other");
    for words in ["-r now", "-r +5", "-k now"] {
        let refusal = Err("already running.".into());
        assert_eq!(result(words, &mut system), refusal, "{words}");
    }
    assert!(told.try_recv().is_err());
    let id = std::fs::read_to_string(system.dir.join("pid")).unwrap();
    assert_eq!(id, format!("{}\n", other.id()));
    other.kill().unwrap();
    other.wait().unwrap();
    std::fs::remove_dir_all(&system.dir).unwrap();
}

/// A countdown that is killed leaves its file, and its ID can go to another process.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_is_left_over_stops_no_shutdown() {
    let (mut other, mut system, _told) = other("left");
    let pid = system.dir.join("pid");
    let goes = |system: &mut System, what: &str| {
        let asked = Err("asked Restart None".into());
        assert_eq!(result("-r now", system), asked, "{what}");
        assert!(!pid.exists(), "{what}");
    };
    let before = SystemTime::now() - Duration::from_secs(60);
    let file = File::options().write(true).open(&pid).unwrap();
    file.set_modified(before).unwrap();
    goes(&mut system, "a shutdown that started later");
    other.kill().unwrap();
    let state = || bu_proc::Proc::new("/").stat(other.id()).unwrap().state;
    while state() != b'Z' {
        std::thread::yield_now();
    }
    std::fs::write(&pid, format!("{}\n", other.id())).unwrap();
    goes(
        &mut system,
        "one that has ended, which its parent has not seen",
    );
    // Process 1 always runs, and is another program. Nobody has the second ID.
    for old in ["1\n", "2147483647\n", "", "0\n", "one\n"] {
        std::fs::write(&pid, old).unwrap();
        goes(&mut system, old);
    }
    other.wait().unwrap();
    std::fs::remove_dir_all(&system.dir).unwrap();
}

#[test]
fn modifier_without_halt_is_a_usage_error() {
    let err = Options::parse(["-kP", "now"].into_iter().map(OsString::from))
        .err()
        .unwrap();
    let usage = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<Usage>())
        .unwrap();
    assert_eq!(
        usage.0,
        "-H and -P flags can only be used along with -h flag."
    );
}

#[test]
fn options_stand_anywhere_and_the_last_action_counts() {
    let parse = |s: &str| Options::parse(s.split_whitespace().map(OsString::from));
    let warn = parse("now -k").unwrap();
    assert!(warn.warn && warn.stop().is_none());
    assert_eq!(parse("now -r").unwrap().stop(), Some(Stop::Restart));
    assert_eq!(parse("-rh now").unwrap().stop(), Some(Stop::Down));
    assert_eq!(parse("-hr now").unwrap().stop(), Some(Stop::Restart));
    assert_eq!(parse("now -- -k").unwrap().message, b"-k ");
    assert_eq!(parse("-k now -h hello").unwrap().message, b"hello ");
    for (option, known) in [("-n", false), ("-f", LINUX), ("-F", LINUX), ("-t5", LINUX)] {
        let error = parse(&format!("{option} -r now")).err();
        assert_eq!(error.is_none(), known, "{option}");
        assert!(error.is_none_or(|e| e.to_string().contains("not supported")));
    }
}

/// A system in a directory of its own, whose broadcasts go to the channel.
fn system(name: &str, ready: fn() -> io::Result<()>) -> (System, std::sync::mpsc::Receiver<u32>) {
    let dir = std::env::temp_dir().join(format!("shutdown-{name}-{}", std::process::id()));
    let (tx, rx) = std::sync::mpsc::channel();
    let system = System {
        top: dir.clone(),
        nologin: dir.join("nologin"),
        pid: None,
        allow: dir.join("allow"),
        dir,
        root: true,
        ready,
        ask: |stop, seconds| Err(io::Error::other(format!("asked {stop:?} {seconds:?}"))),
        broadcast: Box::new(move |_, left| tx.send(left).unwrap()),
        started: || (),
        counts: false,
        failed: Box::new(|_, why| panic!("{why}")),
    };
    (system, rx)
}

#[test]
fn nothing_is_announced_without_an_init_to_ask() {
    let run = |words: &str, system: &mut System| {
        Options::parse(words.split_whitespace().map(OsString::from))
            .unwrap()
            .run(system)
    };
    let (mut none, told) = system("none", || Err(io::Error::other("no init")));
    for words in ["-r now", "-hP now", "now", "-r +5"] {
        assert_eq!(run(words, &mut none).unwrap_err().to_string(), "no init");
        assert!(told.try_recv().is_err(), "{words}");
        assert!(!none.dir.exists());
    }
    // A warning asks no init.
    run("-kr now", &mut none).unwrap();
    assert_eq!(told.try_recv(), Ok(0));

    let (mut one, told) = system("one", || Ok(()));
    assert_eq!(
        run("-r now", &mut one).unwrap_err().to_string(),
        "asked Restart None"
    );
    assert_eq!(told.try_recv(), Ok(0));
    for system in [none, one] {
        std::fs::remove_dir_all(system.dir).unwrap();
    }
}

#[test]
fn minutes_that_are_told() {
    let told = |words: &str| {
        let opts = Options::parse(words.split_whitespace().map(OsString::from)).unwrap();
        (1..=opts.delay)
            .rev()
            .filter(|&left| opts.tells(left))
            .collect::<Vec<_>>()
    };
    // The shutdown of sysvinit 3.14 told of these.
    let last = [10, 9, 8, 7, 6, 5, 4, 3, 2, 1];
    let hours = [360, 300, 240, 180, 150, 120, 90, 60, 45, 30, 15];
    assert_eq!(told("+400"), [&hours[..], &last].concat());
    assert_eq!(told("+12"), [&[12][..], &last].concat());
    assert_eq!(told("-q +130"), [120, 60, 10, 5]);
    assert_eq!(told("-q +14"), [14, 10, 5]);
    assert_eq!(told("-Q +14"), [14]);
    assert_eq!(told("-Q +15"), []);
}

#[test]
fn text_on_the_terminals() {
    let text = |words: &[&str], left| {
        let opts = Options::parse(words.iter().map(OsString::from)).unwrap();
        let text = String::from_utf8(opts.notice(left)).unwrap();
        let (heading, rest) = text.split_once("):\r\n\r\n").unwrap();
        assert!(heading.starts_with("\r\nBroadcast message from "));
        rest.to_owned()
    };
    assert_eq!(
        text(&["-r", "+5", "back at", "nine\x1b"], 5),
        "back at nine^[ \r\n\rThe system is going DOWN for reboot in 5 minutes!\r\n"
    );
    assert_eq!(
        text(&["-hP", "+1"], 1),
        "\rThe system is going DOWN for system halt in 1 minute!\r\n"
    );
    assert_eq!(
        text(&["now"], 0),
        "\rThe system is going down to maintenance mode NOW!\r\n"
    );
    assert_eq!(text(&["-c", "never", "mind"], 0), "never mind \r\n");
}

#[test]
fn users_who_may_shut_down() {
    let on = |user: &str, line: &str, list: &str| {
        let record = bu_utmp::Record {
            kind: bu_utmp::USER,
            user: user.into(),
            line: line.into(),
            ..Default::default()
        };
        at_console(&[record], list.as_bytes())
    };
    assert!(on("root", "tty1", ""));
    assert!(on("ann", "tty2", "# operators\n\nbob\nann\n"));
    assert!(!on("eve", "tty2", "bob\nann\n"));
    assert!(!on("#ann", "tty2", "#ann\n"));
    // Whoever comes over the network or a serial line is not at the console.
    for line in ["pts/0", "ttyS0", "console"] {
        assert!(!on("root", line, "root\n"), "{line}");
    }
}
