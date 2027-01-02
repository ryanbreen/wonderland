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

fn shared(name: &str) -> (std::path::PathBuf, Command) {
    let folder = std::env::temp_dir().join(format!("curl-{name}-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let mut curl = Command::new(env!("CARGO_BIN_EXE_curl"));
    curl.arg("-q").stdout(std::process::Stdio::piped());
    (folder, curl)
}

#[test]
fn many_transfers_to_one_slow_reader_lose_nothing() {
    let (folder, mut curl) = shared("slow");
    let text = |n: usize| format!("{n} ").repeat(n * 40);
    curl.arg("-sZ");
    for n in 1..=40 {
        std::fs::write(folder.join(n.to_string()), text(n)).unwrap();
        curl.arg(format!("file://{}/{n}", folder.display()));
    }
    for _ in 0..25 {
        let mut child = curl.spawn().unwrap();
        let mut slow = child.stdout.take().unwrap();
        let (mut all, mut room) = (0, [0; 3000]);
        while let Ok(n @ 1..) = slow.read(&mut room) {
            all += n;
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        assert!(child.wait().unwrap().success());
        assert_eq!(all, (1..=40).map(|n| text(n).len()).sum::<usize>());
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_file_stays_when_standard_output_fails() {
    let (folder, mut curl) = shared("stays");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let saved = folder.join("saved");
    let mut child = curl
        .args(["-sZ", "--remove-on-error", "--parallel-immediate"])
        .args(["-o", "-", &format!("{url}/a"), "-o"])
        .arg(&saved)
        .arg(format!("{url}/b"))
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut sockets = [0, 1].map(|_| {
        let mut socket = listener.accept().unwrap().0;
        let mut request = [0; 6];
        socket.read_exact(&mut request).unwrap();
        (request[5], socket)
    });
    sockets.sort_by_key(|(name, _)| *name);
    let [(_, shown), (_, file)] = &mut sockets;
    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\none";
    // The text waits for its rest while the file arrives, and nobody reads it.
    let wait = || std::thread::sleep(std::time::Duration::from_millis(300));
    shown.write_all(head).unwrap();
    wait();
    file.write_all(head).unwrap();
    file.write_all(b"two").unwrap();
    wait();
    let _ = shown.write_all(b"two");
    assert_eq!(child.wait().unwrap().code(), Some(23));
    assert_eq!(std::fs::read(&saved).unwrap(), b"onetwo");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_meter_keeps_no_error_to_itself() {
    let (folder, mut curl) = shared("meter-there");
    std::fs::write(folder.join("small"), "small").unwrap();
    curl.args(["--stderr", "-"]);
    curl.arg(format!("file://{}/small", folder.display()));
    let mut child = curl.spawn().unwrap();
    drop(child.stdout.take());
    assert_eq!(child.wait().unwrap().code(), Some(23));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A server that has accepted a request gets it only once, whatever fails later.
#[test]
fn an_accepted_request_goes_out_once() {
    let post = ["-d", "quantity=1"];
    let moved = "303 See Other\r\nLocation: http://name.invalid/";
    let there = "307 Temporary Redirect\r\nLocation: http://name.invalid/";
    for (args, reply, tries) in [
        (&post[..], moved, 1),
        // This server only names another one, and that one cannot be reached.
        (&post, there, 2),
        // The answer is cut, in its text and behind the first line of its header.
        (&["-d", "x", "--retry-all-errors"], "200 OK\r\nX: y", 1),
        (&["-d", "x", "--retry-all-errors"], "201 Created\r\n", 1),
        (&["-X", "DELETE"], moved, 1),
        // The server did not accept it, and a page can be asked for again.
        (&post, "503 Service Unavailable\r\nX: y", 2),
        (&["-G", "-d", "x"], moved, 2),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let mut count = 0;
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut request = [0; 4096];
                let size = socket.read(&mut request).unwrap();
                if request[..size].starts_with(b"END") {
                    break;
                }
                count += 1;
                let rest = "\r\nConnection: close\r\nContent-Length: 2\r\n\r\n.";
                let rest = if reply.ends_with('\n') { "" } else { rest };
                write!(socket, "HTTP/1.1 {reply}{rest}").unwrap();
            }
            count
        });
        let out = Command::new(env!("CARGO_BIN_EXE_curl"))
            .args(["-L", "--noproxy", "*", "--retry", "1", "--retry-delay", "1"])
            .args(args)
            .arg(&url)
            .output()
            .unwrap();
        let end = url.trim_start_matches("http://").trim_end_matches('/');
        std::net::TcpStream::connect(end).unwrap().write_all(b"END").unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(served.join().unwrap(), tries, "{args:?} {reply}: {text}");
        assert_eq!(text.contains("so there is no other try"), tries == 1, "{text}");
    }
}
