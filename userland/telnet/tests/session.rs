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

/// Debian's telnet looks up no host for these.
#[test]
fn open_with_a_question_shows_its_usage() {
    let usage = "usage: open [-4] [-6] [-l user] [-b addr] [-a] host-name [port]\n";
    for words in ["?", "help", "-4 ?", "127.0.0.1 ?"] {
        let shown = telnet(&[], &format!("open {words}\nquit\n")).stdout;
        let shown = String::from_utf8(shown).unwrap();
        assert_eq!(shown, format!("telnet> {usage}telnet> "), "{words}");
    }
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
        // telnet ends when the server closes first, so wait for it to do that.
        stream.read_to_end(&mut text).unwrap();
    }
    drop(script);
    assert!(child.wait_with_output().unwrap().status.success());
}

/// RFC 854: the server drops what it has not read, up to the mark. A server that keeps
/// urgent data apart is left with the second byte of the mark, which does nothing.
#[test]
fn a_mark_leaves_no_half_of_a_command() {
    let (port, server) = server(|mut stream| {
        let mut text = Vec::new();
        stream.read_to_end(&mut text).unwrap();
        text
    });
    telnet(&["127.0.0.1", &port], "one\n\x1dsend synch\ntwo\n");
    assert_eq!(server.join().unwrap(), b"one\r\n\xf2two\r\n");
}

/// The text that a program wrote before Control-C reached it must not scroll by.
#[test]
fn text_ahead_of_a_mark_does_not_show() {
    use std::os::fd::AsFd;
    let (go, wait) = std::sync::mpsc::channel();
    let (port, server) = server(move |mut stream| {
        stream.write_all(b"first ").unwrap();
        wait.recv().unwrap();
        // Telnet is stopped, so all of this waits for it.
        stream.write_all(&[b'x'; 5000]).unwrap();
        stream.write_all(b"\xff\xfb\x01").unwrap();
        bu_sys::socket::send_urgent(stream.as_fd(), b"\xff").unwrap();
        stream.write_all(b"\xf2last").unwrap();
        stream
    });
    let mut child = command(&["127.0.0.1", &port]).spawn().unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut shown = Vec::new();
    let mut byte = [0];
    while !shown.ends_with(b"first ") {
        out.read_exact(&mut byte).unwrap();
        shown.push(byte[0]);
    }
    let signal = |name: &str| {
        let pid = child.id().to_string();
        assert!(Command::new("kill")
            .args([name, &pid])
            .status()
            .unwrap()
            .success());
    };
    signal("-STOP");
    go.send(()).unwrap();
    let mut stream = server.join().unwrap();
    signal("-CONT");
    // The option ahead of the mark counts all the same.
    let mut answer = [0; 3];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(answer, *b"\xff\xfd\x01");
    drop(stream);
    out.read_to_end(&mut shown).unwrap();
    child.wait().unwrap();
    assert!(shown.ends_with(b"first last"), "{} bytes", shown.len());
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

/// Whoever can write the file could run programs as the user.
#[test]
fn a_startup_file_that_others_can_write_does_nothing() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let home = std::env::temp_dir().join(format!("telnet-home-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let file = home.join(".telnetrc");
    fs::write(&file, "DEFAULT !echo it ran\n").unwrap();
    for (mode, runs) in [(0o644, true), (0o666, false)] {
        fs::set_permissions(&file, PermissionsExt::from_mode(mode)).unwrap();
        let (port, server) = server(drop);
        let mut telnet = command(&["127.0.0.1", &port]);
        let out = telnet.env("HOME", &home).output().unwrap();
        server.join().unwrap();
        let text = [out.stdout, out.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        assert_eq!(text.contains("it ran"), runs, "{text}");
        assert_eq!(text.contains("is not used"), !runs, "{text}");
    }
    fs::remove_dir_all(home).unwrap();
}
