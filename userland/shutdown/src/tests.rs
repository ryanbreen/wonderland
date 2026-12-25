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
    let opts = Options::parse(
        ["-r", "+5", "back", "at nine"]
            .into_iter()
            .map(OsString::from),
    )
    .unwrap();
    let (sent, answer) = std::sync::mpsc::channel();
    system.broadcast = Box::new(move |_, left| {
        assert_eq!(left, 5);
        let text = std::fs::read_to_string(&block).unwrap();
        assert!(text.starts_with("\nThe system is going down on "));
        assert!(text.ends_with("\n\nback at nine \n"), "{text:?}");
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

#[test]
fn a_countdown_of_another_program_stays() {
    let (mut system, told) = system("other", || Ok(()));
    std::fs::create_dir(&system.dir).unwrap();
    let pid = system.dir.join("pid");
    system.pid = Some(pid.clone());
    let mut run = |words: &str| {
        Options::parse(words.split_whitespace().map(OsString::from))
            .unwrap()
            .run(&mut system)
            .map_err(|e| e.to_string())
    };
    // Process 1 always runs, and stands for the other countdown.
    std::fs::write(&pid, "1\n").unwrap();
    for words in ["-r now", "-r +5", "-k now"] {
        assert_eq!(run(words), Err("already running.".into()), "{words}");
    }
    assert!(told.try_recv().is_err());
    assert_eq!(std::fs::read(&pid).unwrap(), b"1\n");
    // Nobody has such an ID, and a file without one is no countdown.
    for old in ["2147483647\n", "", "0\n", "one\n"] {
        std::fs::write(&pid, old).unwrap();
        assert_eq!(run("-k now"), Ok(()), "{old:?}");
        assert!(!pid.exists(), "{old:?}");
    }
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
