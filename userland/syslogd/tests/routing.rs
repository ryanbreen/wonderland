use std::{
    fs,
    io::Write,
    net::{Ipv4Addr, UdpSocket},
    os::unix::{ffi::OsStrExt, net::UnixDatagram},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("log-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}
fn daemon(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_syslogd"));
    cmd.current_dir(dir)
        .args(["-n", "-p", "sock", "-f", "rules"]);
    cmd
}
fn input(dir: &Path, data: &[u8]) {
    let mut child = daemon(dir)
        .args(["--input", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn local_headers() {
    let dir = scratch("local");
    let log = dir.join("messages");
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    input(
        &dir,
        b"<13>Dec 19 01:02:03 job: stamped\n<4>kernel: boot\xff\n",
    );
    let bytes = fs::read(log).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let fields = bu_sys::system_fields().unwrap();
    let host = fields[1].as_bytes();
    let mut lines = bytes.split(|&c| c == b'\n');
    assert_eq!(
        lines.next().unwrap(),
        [b"Dec 19 01:02:03 ".as_slice(), host, b" job: stamped"].concat()
    );
    let boot = lines.next().unwrap();
    assert_eq!(boot[9], b':');
    assert_eq!(
        &boot[15..],
        [b" ".as_slice(), host, b" kernel: boot\xff"].concat()
    );
}

#[test]
fn udp_peer() {
    let dir = scratch("udp");
    let log = dir.join("messages");
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    let bind = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = bind();
    let addr = bind().local_addr().unwrap();
    let mut child = daemon(&dir)
        .args([
            "-r",
            "-b",
            &addr.ip().to_string(),
            "-B",
            &addr.port().to_string(),
        ])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let local = UnixDatagram::unbound().unwrap();
    // The log is there before the port is.
    let is_ready = || fs::read_to_string(&log).is_ok_and(|text| text.contains("ready"));
    while !is_ready() && Instant::now() < deadline {
        let _ = local.send_to(b"<13>ready", dir.join("sock"));
        std::thread::sleep(Duration::from_millis(10));
    }
    client
        .send_to(b"<13>Dec 19 01:02:03 job: udp", addr)
        .unwrap();
    // More than one "ready" can be on its way, and come after it.
    let expected = "Dec 19 01:02:03 localhost job: udp\n";
    let has = || fs::read_to_string(&log).is_ok_and(|text| text.contains(expected));
    while !has() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    child.wait().unwrap();
    let result = fs::read_to_string(log).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.contains(expected), "{result:?}");
}

#[test]
fn continued_fifo() {
    use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt};
    let dir = scratch("fifo");
    let fifo = dir.join("pipe");
    bu_sys::make_node(&fifo, bu_sys::S_IFIFO | 0o600, 0).unwrap();
    let mut reader = OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
        .open(&fifo)
        .unwrap();
    fs::write(
        dir.join("rules"),
        format!("*.info;\\\n  mail.none |{}\n", fifo.display()),
    )
    .unwrap();
    input(&dir, b"<19>exclude\n<13>include\n");
    let mut data = Vec::new();
    reader.read_to_end(&mut data).unwrap();
    assert!(data.ends_with(b" include\n"));
    assert!(!data.windows(7).any(|w| w == b"exclude"));
    fs::remove_dir_all(dir).unwrap();
}

/// A pipe that is missing or that nobody reads is no error, as for inetutils-syslogd.
#[test]
fn nobody_at_the_pipe() {
    let dir = scratch("nobody");
    bu_sys::make_node(&dir.join("alone"), bu_sys::S_IFIFO | 0o600, 0).unwrap();
    let mut rules = String::new();
    for name in ["|none", "|alone", "log"] {
        let (mark, name) = name.split_at(name.starts_with('|').into());
        rules += &format!("*.* {mark}{}\n", dir.join(name).display());
    }
    fs::write(dir.join("rules"), rules).unwrap();
    input(&dir, b"<13>one\n<13>two\n");
    let log = fs::read_to_string(dir.join("log")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        log.matches("pipe").count() + log.matches("syslogd: ").count(),
        0,
        "{log}"
    );
    assert!(log.ends_with(" two\n"));
}

/// What inetutils-syslogd 2:2.6-3+deb13u3 wrote for these rules and messages,
/// without its own line about the start. The first line is no rule there either.
#[test]
fn program_blocks_and_wrong_lines() {
    let dir = scratch("blocks");
    let blocks = [
        ("all", ""),
        ("foo", "!foo"),
        ("bare", "!"),
        ("list", "!bar,foo"),
        ("dash", "! baz"),
        ("hash", "#!FOO"),
        ("slash", "!a"),
        ("under", "!foo_y"),
        ("pid", "!foo[3]"),
        ("star", "!*"),
    ];
    let mut rules = "bad.sel /dev/null\n".to_string();
    for (name, line) in blocks {
        rules += &format!("{line}\n*.* {}\n", dir.join(name).display());
    }
    fs::write(dir.join("rules"), rules).unwrap();
    let messages = [
        "foo: one",
        "bar[12]: two",
        "foo[3]: three",
        "foobar: four",
        "baz-x: five",
        "a/b: six",
        "FOO: seven",
        "foo_y: eight",
        "foo",
    ];
    let mut data = String::new();
    for message in messages {
        data += &format!("<11>{message}\n");
    }
    input(&dir, data.as_bytes());
    let chosen: Vec<String> = blocks
        .iter()
        .map(|(name, _)| {
            let log = fs::read_to_string(dir.join(name)).unwrap_or_default();
            messages
                .iter()
                .enumerate()
                .filter(|(_, m)| log.lines().any(|l| l.ends_with(&format!(" {m}"))))
                .map(|(i, _)| char::from(b'1' + i as u8))
                .collect()
        })
        .collect();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        chosen,
        [
            "123456789",
            "139",
            "139",
            "2",
            "",
            "7",
            "6",
            "8",
            "3",
            "123456789"
        ]
    );
}

/// A log that may not grow, as on a full disk, while somebody else writes to it.
#[test]
fn a_log_keeps_the_lines_of_others() {
    let dir = scratch("others");
    let log = dir.join("log");
    // The part of a line that an earlier one had room for.
    fs::write(&log, "a part").unwrap();
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    // The limit is 512 or 1024 bytes, and holds for syslogd alone.
    let limited =
        "trap '' XFSZ; ulimit -f 1; exec \"$0\" -n -p sock -f rules -D none -P pid --no-klog";
    let mut child = Command::new("sh")
        .args(["-c", limited, env!("CARGO_BIN_EXE_syslogd")])
        .current_dir(&dir)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&dir.join("pid"), "\n");
    let mut other = fs::OpenOptions::new().append(true).open(&log).unwrap();
    let local = UnixDatagram::unbound().unwrap();
    for n in 0..5_000 {
        if n % 25 == 0 {
            // macOS refuses one when its reader is slow.
            let _ = local.send_to(
                format!("<13>job {n}: {:200}", "").as_bytes(),
                dir.join("sock"),
            );
        }
        // At once, and not in parts as writeln! does.
        other
            .write_all(format!("line {n} of another\n").as_bytes())
            .unwrap();
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let text = fs::read_to_string(&log).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let lost = (0..5_000).filter(|n| !text.contains(&format!("line {n} of another\n")));
    assert_eq!(lost.count(), 0);
    assert!(text.starts_with("a part\n"), "{}", &text[..100]);
}

#[test]
fn a_log_says_where_messages_are_missing() {
    let dir = scratch("missing");
    let folder = dir.join("later");
    let log = folder.join("log");
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    let mut child = daemon(&dir)
        .args(["-P", "pid"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&dir.join("pid"), "\n");
    let local = UnixDatagram::unbound().unwrap();
    let say = |text: &[u8]| local.send_to(text, dir.join("sock")).unwrap();
    say(b"<13>Dec 19 01:02:03 job: lost");
    // It is read and lost by then.
    std::thread::sleep(Duration::from_millis(300));
    fs::create_dir(&folder).unwrap();
    say(b"<13>Dec 19 01:02:04 job: there");
    say(b"<13>Dec 19 01:02:05 job: again");
    wait_for(&log, "again");
    child.kill().unwrap();
    child.wait().unwrap();
    let text = fs::read_to_string(&log).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0].starts_with("Dec 19 01:02:04 ")
            && lines[0].contains(" syslogd: messages are missing here: ")
    );
    assert!(lines[1].ends_with(" job: there") && lines[2].ends_with(" job: again"));
    fs::remove_dir_all(dir).unwrap();
}

/// A host without an address must not hold up the file, whatever the resolver does.
#[test]
fn unknown_host() {
    let dir = scratch("unknown");
    let log = dir.join("messages");
    fs::write(
        dir.join("rules"),
        format!("*.* @no-such-host.invalid\n*.* {}\n", log.display()),
    )
    .unwrap();
    let mut child = daemon(&dir).stderr(Stdio::null()).spawn().unwrap();
    let local = UnixDatagram::unbound().unwrap();
    let start = Instant::now();
    while local.send_to(b"<13>ready", dir.join("sock")).is_err()
        && start.elapsed() < Duration::from_secs(3)
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let sent = Instant::now();
    for i in 0..20 {
        let message = format!("<13>job: {i}");
        local.send_to(message.as_bytes(), dir.join("sock")).unwrap();
    }
    let last = b" job: 19\n";
    while !fs::read(&log).unwrap_or_default().ends_with(last)
        && sent.elapsed() < Duration::from_secs(3)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.kill();
    child.wait().unwrap();
    let result = fs::read(&log).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.ends_with(last), "{:?}", result.escape_ascii());
}

/// Start the daemon, and wait until its log has the line about that.
fn started(cmd: &mut Command, log: &Path) -> Child {
    let child = cmd.stderr(Stdio::null()).spawn().unwrap();
    wait_for(log, "): restart");
    child
}
fn wait_for(log: &Path, text: &str) {
    let start = Instant::now();
    while !fs::read_to_string(log).is_ok_and(|t| t.contains(text)) {
        assert!(start.elapsed() < Duration::from_secs(10), "no {text}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The lines that inetutils-syslogd 2:2.6-3+deb13u3 wrote for these messages, with its
/// own name and version in the lines about the start.
#[test]
fn copies_are_counted_and_the_end_is_logged() {
    let dir = scratch("copies");
    let (log, other) = (dir.join("messages"), dir.join("more"));
    fs::create_dir(dir.join("d")).unwrap();
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    // The block of one file does not reach into the next.
    let rules = ["a", "b"].map(|name| dir.join("d").join(name));
    fs::write(&rules[0], "!none\n").unwrap();
    fs::write(&rules[1], format!("mail.* {}\n", other.display())).unwrap();
    let mut cmd = daemon(&dir);
    cmd.args(["-D", "d", "-a", "second", "-P", "pid", "--no-klog"]);
    let mut child = started(&mut cmd, &log);
    let pid = i32::try_from(child.id()).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("pid")).unwrap(),
        format!("{pid}\n")
    );
    let local = UnixDatagram::unbound().unwrap();
    let send = |socket: &str, text: &str| local.send_to(text.as_bytes(), dir.join(socket)).unwrap();
    for text in ["one", "one", "one", "two", "two", "one"] {
        send("sock", &format!("<13>Dec 19 01:02:03 job: {text}"));
    }
    wait_for(
        &log,
        "job: two\nDec 19 01:02:03 HOST job: two\nDec 19 01:02:03 HOST job: one"
            .replace("HOST", &host())
            .as_str(),
    );
    // Each socket has its own queue.
    send("second", "<22>Dec 19 01:02:04 job: mail");
    wait_for(&log, "job: mail");
    bu_sys::signal::kill(pid, bu_sys::signal::SIGHUP).unwrap();
    let start = Instant::now();
    while fs::read_to_string(&log).unwrap().matches("restart").count() < 2 {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    bu_sys::signal::kill(pid, bu_sys::signal::SIGTERM).unwrap();
    assert!(child.wait().unwrap().success());
    let (text, more) = (fs::read_to_string(&log), fs::read_to_string(&other));
    let left = ["sock", "second", "pid"].map(|name| dir.join(name).exists());
    fs::remove_dir_all(dir).unwrap();
    let text = text.unwrap().replace(&format!(" {} ", host()), " ");
    let version = format!(
        "syslogd (Wonderland {}): restart",
        env!("CARGO_PKG_VERSION")
    );
    let lines: Vec<_> = text.lines().map(|line| line[16..].to_string()).collect();
    assert_eq!(
        lines,
        [
            &version,
            "job: one",
            "last message repeated 2 times",
            "job: two",
            "job: two",
            "job: one",
            "job: mail",
            &version,
            "syslogd: exiting on signal 15",
        ]
    );
    assert!(more.unwrap().ends_with(" job: mail\n"));
    assert_eq!(left, [false; 3]);
}

fn host() -> String {
    bu_sys::system_fields().unwrap()[1]
        .to_string_lossy()
        .into_owned()
}

/// The command ends when the daemon listens, or with its error.
#[test]
fn the_background_tells_how_it_started() {
    let dir = scratch("back");
    let log = dir.join("messages");
    fs::write(dir.join("rules"), format!("*.* {}\n", log.display())).unwrap();
    let start = |socket: &str| {
        Command::new(env!("CARGO_BIN_EXE_syslogd"))
            .current_dir(&dir)
            .args([
                "-f",
                "rules",
                "-D",
                "none",
                "-P",
                "pid",
                "--no-klog",
                "-p",
                socket,
            ])
            .output()
            .unwrap()
    };
    let failed = start("no/socket");
    assert_eq!(failed.status.code(), Some(64));
    assert_eq!(
        failed.stderr,
        b"syslogd: no/socket: No such file or directory\n"
    );
    let done = start("sock");
    assert!(done.status.success() && done.stderr.is_empty(), "{done:?}");
    let local = UnixDatagram::unbound().unwrap();
    local.send_to(b"<13>job: ready", dir.join("sock")).unwrap();
    wait_for(&log, "job: ready");
    let pid = fs::read_to_string(dir.join("pid")).unwrap();
    // The folder where it was started is free.
    #[cfg(target_os = "linux")]
    assert_eq!(fs::read_link(format!("/proc/{}/cwd", pid.trim())).unwrap(), Path::new("/"));
    bu_sys::signal::kill(pid.trim().parse().unwrap(), bu_sys::signal::SIGTERM).unwrap();
    wait_for(&log, "exiting on signal 15");
    fs::remove_dir_all(dir).unwrap();
}

/// What a message says about its sender does not count: the journal has what the kernel says, where it says it.
#[test]
fn journal_names_the_sender_that_the_kernel_names() {
    use bu_journal::record;
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("journal");
    let folder = dir.join("journal");
    fs::write(
        dir.join("rules"),
        format!("*.* {}\n", dir.join("all").display()),
    )
    .unwrap();
    let mut cmd = daemon(&dir);
    cmd.args(["-D", "none", "-P", "pid", "--no-klog", "--journal=journal"]);
    let mut child = started(&mut cmd, &dir.join("all"));
    let local = UnixDatagram::unbound().unwrap();
    let forged = b"<38>Dec 19 01:02:03 sshd[1]: Accepted";
    local.send_to(forged, dir.join("sock")).unwrap();
    wait_for(&dir.join("all"), "Accepted");
    let pid = i32::try_from(child.id()).unwrap();
    bu_sys::signal::kill(pid, bu_sys::signal::SIGTERM).unwrap();
    assert!(child.wait().unwrap().success());
    let files = record::files(&folder).unwrap();
    let file = record::path(&folder, files[0]);
    let modes =
        [&folder, &file].map(|path| fs::metadata(path).unwrap().permissions().mode() & 0o777);
    let bytes = fs::read(&file).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((files, modes), (vec![1], [0o750, 0o640]));
    let entries: Vec<_> = bytes
        .split(|&c| c == b'\n')
        .filter_map(record::Record::decode)
        .collect();
    let numbers: Vec<_> = entries.iter().map(|entry| entry.number).collect();
    assert_eq!(numbers, [1, 2, 3]);
    let entry = &entries[1];
    assert_eq!(
        (entry.tag, entry.tag_pid, entry.text),
        (b"sshd".as_slice(), Some(1), b"Accepted".as_slice())
    );
    let told = cfg!(any(target_os = "linux", target_os = "breenix"));
    assert_eq!(entry.pid, told.then(std::process::id));
}
