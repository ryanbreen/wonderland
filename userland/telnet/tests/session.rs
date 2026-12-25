//! Sessions from a pipe, with a server that says what a test wants.
#![forbid(unsafe_code)]
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Output, Stdio},
    thread::{spawn, JoinHandle},
    time::Duration,
};

const LONG: Duration = Duration::from_secs(20);

/// A server for one connection.
fn server<T: Send + 'static>(
    talk: impl FnOnce(TcpStream) -> T + Send + 'static,
) -> (String, JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let run = move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        talk(stream)
    };
    (port, spawn(run))
}

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_telnet"));
    command
        .args(args)
        .envs([("USER", "me"), ("HOME", "/nonexistent")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn telnet(args: &[&str], input: &str) -> Output {
    let mut child = command(args).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn all(mut stream: TcpStream) -> String {
    let mut text = Vec::new();
    stream.read_to_end(&mut text).unwrap();
    String::from_utf8_lossy(&text).into_owned()
}

#[test]
fn lines_after_a_command_go_to_the_server() {
    let (port, server) = server(all);
    let script = format!("open 127.0.0.1 {port}\r\nEHLO example.org\r\nNOOP\nQUIT\r");
    telnet(&[], &script);
    assert_eq!(
        server.join().unwrap(),
        "EHLO example.org\r\nNOOP\r\nQUIT\r\0"
    );
}

#[test]
fn a_name_is_for_one_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut child = command(&[]).spawn().unwrap();
    let mut script = child.stdin.take().unwrap();
    // An open with -a turns autologin on, as in the original.
    for (options, name) in [
        ("", ""),
        ("-l alice", "alice"),
        ("", ""),
        ("-a", "me"),
        ("", "me"),
    ] {
        writeln!(script, "open {options} 127.0.0.1 -{port}").unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        // Take the option for variables, and ask for USER.
        stream
            .write_all(b"\xff\xfd\x27\xff\xfa\x27\x01\0USER\xff\xf0")
            .unwrap();
        let mut text = Vec::new();
        let mut byte = [0];
        while !text.ends_with(b"USER\xff\xf0") {
            let known = text.windows(6).any(|part| part == b"\0USER\x01");
            if known && text.ends_with(b"\xff\xf0") {
                break;
            }
            stream.read_exact(&mut byte).unwrap();
            text.push(byte[0]);
        }
        let value = match name {
            "" => String::new(),
            name => format!("\x01{name}"),
        };
        let end = [b"\0USER", value.as_bytes(), b"\xff\xf0"].concat();
        assert!(text.ends_with(&end), "{options}: {text:?}");
        script.write_all(b"\x1dclose\n").unwrap();
    }
    drop(script);
    assert!(child.wait_with_output().unwrap().status.success());
}

#[test]
fn a_server_that_does_not_stop_is_left() {
    let (port, server) = server(|mut stream| {
        let text = [b'x'; 64 * 1024];
        while stream.write_all(&text).is_ok() {}
    });
    let output = telnet(&["127.0.0.1", &port], "");
    server.join().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"Connection closed by foreign host.\n");
}
