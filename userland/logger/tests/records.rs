use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, UdpSocket},
    os::unix::net::UnixDatagram,
    process::{Command, Stdio},
    time::Duration,
};

fn logger() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_logger"));
    c.args([
        "--no-act",
        "--socket-errors=off",
        "-s",
        "-t",
        "job",
        "--rfc5424=notime,nohost,notq",
    ]);
    c
}

#[test]
fn bounded_records() {
    let mut child = logger()
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        input.write_all(&vec![b'x'; 400000]).unwrap();
        input.write_all(b"\nafter\n").unwrap();
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());
    let mut rows = out.stderr.split(|&b| b == b'\n');
    let header = b"<13>1 - - job - - - ";
    for body in vec![b'x'; 400000].chunks(1024) {
        assert_eq!(
            rows.next().unwrap().strip_prefix(header).unwrap().len(),
            body.len()
        );
    }
    assert_eq!(
        rows.next().unwrap().strip_prefix(header),
        Some(b"after".as_slice())
    );
    let out = logger().arg("y".repeat(3000)).output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stderr,
        [header.as_slice(), &[b'y'; 1024], b"\n"].concat()
    );
}

#[test]
fn pid_field_matches_child() {
    let child = logger()
        .args(["-i", "ok"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stderr,
        format!("<13>1 - - job {pid} - - ok\n").as_bytes()
    );
}

fn to_server(port: u16, options: &[&str], input: &[u8]) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_logger"))
        .args(["-n", "127.0.0.1", "-P", &port.to_string(), "-t", "job"])
        .args(options)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_server_gets_datagrams_or_a_stream() {
    let limit = Some(Duration::from_secs(10));
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.set_read_timeout(limit).unwrap();
    let port = socket.local_addr().unwrap().port();
    // UDP is what a server gets without -d or -T.
    to_server(port, &["--rfc5424=notime,nohost"], b"one\n\ntwo");
    let mut buf = [0; 99];
    for body in ["one", "", "two"] {
        let n = socket.recv(&mut buf).unwrap();
        let message = format!("<13>1 - - job - - - {body}");
        assert_eq!(buf[..n].escape_ascii().to_string(), message);
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let form = "--rfc5424=notime,nohost";
    for (options, input, stream) in [
        (
            &["-T", form, "a\n<38>1 - - sshd - - - b"][..],
            "",
            "<13>1 - - job - - - a <38>1 - - sshd - - - b\n",
        ),
        (
            &["-T", form][..],
            "one\ntwo\n",
            "<13>1 - - job - - - one\n<13>1 - - job - - - two\n",
        ),
        (
            &["-T", form, "--octet-count"],
            "one\ntwo\n",
            "23 <13>1 - - job - - - one23 <13>1 - - job - - - two",
        ),
    ] {
        to_server(port, options, input.as_bytes());
        let mut text = String::new();
        let (mut client, _) = listener.accept().unwrap();
        client.set_read_timeout(limit).unwrap();
        client.read_to_string(&mut text).unwrap();
        assert_eq!(text, stream);
    }
}

/// A program that writes to logger goes on when the log is started again.
#[test]
fn a_new_log_gets_the_next_message() {
    let dir = std::env::temp_dir().join(format!("logger-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("log");
    let bind = || {
        let _ = std::fs::remove_file(&path);
        let socket = UnixDatagram::bind(&path).unwrap();
        let limit = Some(Duration::from_secs(10));
        socket.set_read_timeout(limit).unwrap();
        socket
    };
    let first = bind();
    let mut child = Command::new(env!("CARGO_BIN_EXE_logger"))
        .args(["--rfc5424=notime,nohost", "-t", "job", "-u"])
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut buf = [0; 99];
    input.write_all(b"one\n").unwrap();
    let n = first.recv(&mut buf).unwrap();
    assert!(buf[..n].ends_with(b" one"));
    drop(first);
    let second = bind();
    input.write_all(b"two\n").unwrap();
    let n = second.recv(&mut buf).unwrap();
    assert!(buf[..n].ends_with(b" two"));
    drop(input);
    let ended = child.wait().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(ended.success());
}

/// The system takes a message for a connection that the server has closed, without an error.
#[test]
fn a_server_that_went_away_gets_no_message_in_silence() {
    for back in [true, false] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let mut child = Command::new(env!("CARGO_BIN_EXE_logger"))
            .args(["-T", "-n", "127.0.0.1", "-P", &port])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut got = [0; 1024];
        input.write_all(b"one\n").unwrap();
        let (mut first, _) = listener.accept().unwrap();
        assert!(first.read(&mut got).unwrap() > 0);
        let listener = back.then_some(listener);
        // The system closes it before the next message goes out.
        drop(first);
        input.write_all(b"two\n").unwrap();
        drop(input);
        if let Some(listener) = listener {
            let mut text = String::new();
            let (mut next, _) = listener.accept().unwrap();
            next.read_to_string(&mut text).unwrap();
            assert!(text.ends_with("two\n"), "{text}");
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(i32::from(!back)));
        assert_eq!(out.stderr.is_empty(), back);
    }
}
