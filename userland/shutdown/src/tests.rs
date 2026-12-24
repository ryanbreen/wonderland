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
    assert_eq!(parse("-r +5").request(), Some("shutdown reboot"));
    assert_eq!(parse("-hP now").request(), Some("shutdown poweroff"));
    assert_eq!(parse("-h now").request(), Some("shutdown halt"));
    assert_eq!(parse("-kr now").request(), None);
    assert_eq!(parse("-c").request(), None);
}

#[test]
fn cancellation_releases_login_block() {
    let base = std::env::temp_dir().join(format!("d3-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let socket = base.join("cancel");
    let block = base.join("nologin");
    let opts = Options::parse(["-r", "+5"].into_iter().map(OsString::from)).unwrap();
    let mut peer = None;
    let result = wait_for_cancel(&opts, &base, &socket, &block, |left| {
        assert_eq!(left, 5);
        assert!(block.is_file());
        peer = Some(UnixStream::connect(&socket).unwrap());
    })
    .unwrap();
    assert!(result);
    let mut ack = [0];
    std::io::Read::read_exact(&mut peer.unwrap(), &mut ack).unwrap();
    assert_eq!(ack, *b"1");
    assert!(!block.exists() && !socket.exists());
    std::fs::remove_dir_all(base).unwrap();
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
    assert!(warn.warn && warn.request().is_none());
    assert_eq!(parse("now -r").unwrap().request(), Some("shutdown reboot"));
    assert_eq!(parse("-rh now").unwrap().request(), Some("shutdown halt"));
    assert_eq!(parse("-hr now").unwrap().request(), Some("shutdown reboot"));
    assert_eq!(parse("now -- -k").unwrap().message, b"-k");
    assert_eq!(parse("-k now -h hello").unwrap().message, b"hello");
    for refused in ["-a", "-f", "-F", "-n", "-t5"] {
        let words = format!("{refused} -r now");
        assert!(parse(&words)
            .err()
            .unwrap()
            .to_string()
            .contains("not supported"));
    }
}

/// A system in a directory of its own, whose broadcasts go to the channel.
fn system(name: &str, ready: fn() -> io::Result<()>) -> (System, std::sync::mpsc::Receiver<u32>) {
    let dir = std::env::temp_dir().join(format!("shutdown-{name}-{}", std::process::id()));
    let (tx, rx) = std::sync::mpsc::channel();
    let system = System {
        nologin: dir.join("nologin"),
        dir,
        root: true,
        ready,
        send: |line| Err(io::Error::other(format!("sent {line}"))),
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
        "sent shutdown reboot"
    );
    assert_eq!(told.try_recv(), Ok(0));
}
