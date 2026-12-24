use std::{
    fs,
    io::Write,
    net::{Ipv4Addr, UdpSocket},
    os::unix::{ffi::OsStrExt, net::UnixDatagram},
    path::{Path, PathBuf},
    process::{Command, Stdio},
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
    let deadline = Instant::now() + Duration::from_secs(3);
    let local = UnixDatagram::unbound().unwrap();
    while !log.exists() && Instant::now() < deadline {
        let _ = local.send_to(b"<13>ready", dir.join("sock"));
        std::thread::sleep(Duration::from_millis(10));
    }
    client
        .send_to(b"<13>Dec 19 01:02:03 job: udp", addr)
        .unwrap();
    let expected = b"Dec 19 01:02:03 localhost job: udp\n";
    while !fs::read(&log).unwrap_or_default().ends_with(expected) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    child.wait().unwrap();
    let result = fs::read(log).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.ends_with(expected), "{result:?}");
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
