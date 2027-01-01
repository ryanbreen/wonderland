use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Command, Output},
};

fn peer(args: &[&str], response: &[u8]) -> (Output, String) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let mut child = Command::new(env!("CARGO_BIN_EXE_curl"))
        .args(args)
        .arg(url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "client exited before request"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    // On macOS the socket starts out as the listener is.
    socket.set_nonblocking(false).unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    socket.write_all(response).unwrap();
    drop(socket);
    (
        child.wait_with_output().unwrap(),
        String::from_utf8(request).unwrap(),
    )
}

#[test]
fn partial_response_reports_status() {
    let (out, _) = peer(
        &["-sw", "%{http_code}"],
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nx",
    );
    assert_eq!(out.status.code(), Some(18));
    assert_eq!(out.stdout, b"x200");
}

#[test]
fn report_fields_survive_unknown_name() {
    let (out, _) = peer(
        &[
            "-w",
            "%{content_type} %{unknown}%{remote_ip} %{exitcode} %{time_total}",
        ],
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 0\r\n\r\n",
    );
    assert!(out.status.success());
    assert!(String::from_utf8(out.stderr).unwrap().contains("unknown"));
    let text = String::from_utf8(out.stdout).unwrap();
    let time = text
        .strip_prefix(&format!("text/plain {} 0 ", Ipv4Addr::LOCALHOST))
        .unwrap();
    assert!(time.parse::<f64>().unwrap() >= 0.);
}

#[test]
fn silent_handshake_times_out_before_total_limit() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_curl"))
        .args([
            "-sk",
            "--connect-timeout",
            "0.1",
            "-m",
            "2",
            "-w",
            "%{http_code} %{time_total}",
        ])
        .arg(format!("https://{}/", listener.local_addr().unwrap()))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(28));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.strip_prefix("000 ").unwrap().parse::<f64>().unwrap() < 1.5);
}

#[test]
fn unmatched_login_is_anonymous() {
    let (out, request) = peer(
        &["-n", "--netrc-file", "/dev/null"],
        b"HTTP/1.1 204 No Content\r\n\r\n",
    );
    assert!(out.status.success());
    assert!(!request.contains("Authorization:"));
}

#[test]
fn empty_header_and_suppressed_default() {
    let (out, request) = peer(
        &["-H", "X-Empty;", "-H", "Accept:", "-H", "ignored"],
        b"HTTP/1.1 204 No Content\r\n\r\n",
    );
    assert!(out.status.success());
    assert!(request.contains("\r\nX-Empty:\r\n"));
    assert!(!request.contains("Accept:"));
}

#[test]
fn each_name_of_a_pattern_is_asked_for() {
    for (pattern, transfers) in [("f[1-3]", 3), ("{a,b}", 2), ("{a,b}[1-2]", 4)] {
        let out = Command::new(env!("CARGO_BIN_EXE_curl"))
            .args(["-s", "-w", "%{exitcode}\n"])
            .arg(format!("http://{}:1/{pattern}", Ipv4Addr::LOCALHOST))
            .output()
            .unwrap();
        assert_eq!(out.stdout, "7\n".repeat(transfers).into_bytes());
    }
}

/// As the original does it, a short text for a pipe comes after the last row of the meter,
/// and not in the middle of one.
#[test]
fn text_after_meter() {
    let folder = std::env::temp_dir().join(format!("curl-meter-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("short"), "one\ntwo\n").unwrap();
    let both = std::fs::File::create(folder.join("both")).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_curl"))
        .arg(format!("file://{}/short", folder.display()))
        .stdout(both.try_clone().unwrap())
        .stderr(both)
        .status()
        .unwrap();
    let text = std::fs::read_to_string(folder.join("both")).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(status.success());
    let (rows, last) = text.split_once("one\n").unwrap();
    assert_eq!(last, "two\n");
    assert!(rows.ends_with('\n') && rows.contains("\r100 "), "{rows}");
}
