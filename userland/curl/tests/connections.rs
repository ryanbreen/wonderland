//! Connections the suite's sandbox has no peer for: IPv6 loopback and Unix
//! sockets.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv6Addr, TcpListener},
    os::unix::net::UnixListener,
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
};

fn curl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_curl"))
        .args(["-q", "-sS", "-m", "10"])
        .args(args)
        .env_remove("http_proxy")
        .env_remove("all_proxy")
        .env_remove("ALL_PROXY")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Read one request, answer it, and return its lines.
fn answer<S: Read + Write>(stream: S) -> Vec<String> {
    let mut stream = BufReader::new(stream);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let line = line.trim_end().to_owned();
        if line.is_empty() {
            break;
        }
        lines.push(line);
    }
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n")
        .unwrap();
    lines
}

#[test]
fn an_ipv6_address_reaches_its_server_unless_only_ipv4_is_allowed() {
    let listener = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = thread::spawn(move || answer(listener.accept().unwrap().0));
    let url = format!("http://[::1]:{port}/six");
    let refused = curl(&["-4", &url]);
    assert_ne!(refused.status.code(), Some(0));
    assert!(refused.stdout.is_empty());
    let fetched = curl(&["-6", "-w", "%{remote_ip}", &url]);
    assert_eq!(fetched.stdout, b"ok\n::1", "{fetched:?}");
    let request = peer.join().unwrap();
    assert_eq!(request[0], "GET /six HTTP/1.1");
    assert_eq!(request[1], format!("Host: [::1]:{port}"));
}

#[test]
fn a_unix_socket_takes_the_place_of_the_address() {
    let path = std::env::temp_dir().join(format!("curl-unix-{}", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let peer: JoinHandle<_> = thread::spawn(move || answer(listener.accept().unwrap().0));
    let fetched = curl(&[
        "--unix-socket",
        path.to_str().unwrap(),
        "http://service.example.test/v1",
    ]);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(fetched.stdout, b"ok\n", "{fetched:?}");
    let request = peer.join().unwrap();
    assert_eq!(request[0], "GET /v1 HTTP/1.1");
    assert_eq!(request[1], "Host: service.example.test");
}
