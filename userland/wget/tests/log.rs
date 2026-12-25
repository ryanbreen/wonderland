//! What the log does as a file of the process, which only a process shows.
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// Serve one small file, and return its URL.
fn site() -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/a", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\na\n");
    });
    url
}
fn wget() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wget"));
    command.args(["--no-config", "--no-hsts", "--no-proxy", "-O", "-"]);
    command
}

#[test]
fn the_run_ends_with_the_reader_of_the_log() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let run = wget().arg(site()).stderr(writer).output().unwrap();
    assert_eq!(run.status.code(), Some(1));
    assert!(run.stdout.is_empty());
}

#[test]
fn a_pipe_gets_what_is_there_of_a_slow_stream() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/a", listener.local_addr().unwrap());
    let (seen, wait) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        stream.write_all(b"HTTP/1.0 200 OK\r\n\r\na").unwrap();
        // The rest comes only after a reader had the start.
        wait.recv_timeout(Duration::from_secs(60)).is_ok()
    });
    let mut run = wget()
        .args(["-q", &url])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0];
    run.stdout.as_mut().unwrap().read_exact(&mut first).unwrap();
    let _ = seen.send(());
    assert_eq!((first, server.join().unwrap()), (*b"a", true));
    assert!(run.wait().unwrap().success());
}

#[test]
fn debugging_shows_what_goes_over_the_wire() {
    let url = site();
    let place = url.strip_prefix("http://").unwrap().strip_suffix("/a");
    let mut command = wget();
    command.args(["-d", "--post-data=k=v", &url]);
    let run = command.stdin(Stdio::null()).output().unwrap();
    assert_eq!((run.status.code(), &run.stdout[..]), (Some(0), &b"a\n"[..]));
    let log = String::from_utf8(run.stderr).unwrap();
    for part in [
        "DEBUG output created by Wget ",
        &format!(
            "---request begin---\nPOST /a HTTP/1.1\r\nHost: {}\r\n",
            place.unwrap()
        ),
        "\r\n\r\n---request end---\n[BODY data: k=v]\n",
        "---response begin---\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n---response end---\n",
    ] {
        assert!(log.contains(part), "{part:?} is not in {log}");
    }
}
