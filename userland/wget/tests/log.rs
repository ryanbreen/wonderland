//! What the log does as a file of the process, which only a process shows.
use bu_sys::Signal;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    sync::mpsc,
    thread::JoinHandle,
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

/// Serve one byte, and the rest once the caller says so. The thread tells
/// whether that came.
fn slow() -> (String, mpsc::Sender<()>, JoinHandle<bool>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/a", listener.local_addr().unwrap());
    let (go, wait) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        stream.write_all(b"HTTP/1.0 200 OK\r\n\r\na").unwrap();
        let told = wait.recv_timeout(Duration::from_secs(60)).is_ok();
        let _ = stream.write_all(b"b");
        told
    });
    (url, go, server)
}

#[test]
fn a_pipe_gets_what_is_there_of_a_slow_stream() {
    let (url, go, server) = slow();
    let mut run = wget()
        .args(["-q", &url])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0];
    run.stdout.as_mut().unwrap().read_exact(&mut first).unwrap();
    let _ = go.send(());
    assert_eq!((first, server.join().unwrap()), (*b"a", true));
    assert!(run.wait().unwrap().success());
}

#[test]
fn a_terminal_that_goes_away_leaves_the_run_a_log() {
    let (url, go, server) = slow();
    let dir = format!(
        "{}/hangup-{}",
        env!("CARGO_TARGET_TMPDIR"),
        std::process::id()
    );
    std::fs::create_dir_all(&dir).unwrap();
    let mut run = wget()
        .args(["-nv", &url])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    run.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
    bu_sys::signal::kill(run.id() as i32, Signal::HUP.number()).unwrap();
    let _ = go.send(());
    assert!(server.join().unwrap());
    let run = run.wait_with_output().unwrap();
    assert_eq!((run.status.code(), &run.stdout[..]), (Some(0), &b"b"[..]));
    let said = String::from_utf8(run.stderr).unwrap();
    assert!(
        said.starts_with("\nSIGHUP received.\nRedirecting output to "),
        "{said}"
    );
    let log = std::fs::read_to_string(format!("{dir}/wget-log")).unwrap();
    assert!(
        log.contains(&format!(" URL:{url} [2] -> \"-\" [1]\n")),
        "{log}"
    );
    std::fs::remove_dir_all(dir).unwrap();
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
