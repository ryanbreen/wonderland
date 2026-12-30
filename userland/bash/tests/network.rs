//! `/dev/tcp`, which needs somebody to answer. Refused and wrong addresses are
//! in the suite.
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    time::Duration,
};

/// Both ways of a connection work, on one descriptor and in one command.
#[test]
fn tcp_connections_read_and_write() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        stream.write_all(b"first\nsecond\n").unwrap();
        drop(stream);
        let (mut stream, _) = listener.accept().unwrap();
        let mut text = Vec::new();
        stream.read_to_end(&mut text).unwrap();
        (request, text)
    });
    let output = Command::new(env!("CARGO_BIN_EXE_bash"))
        .args([
            "-c",
            "exec 3<>/dev/tcp/127.0.0.1/$1; printf hello >&3; read -r line <&3; \
             echo \"got $line\"; cat <&3; exec 3>&-; echo bye >/dev/tcp/localhost/$1",
            "bash",
            &port,
        ])
        .output()
        .unwrap();
    assert_eq!(output.stderr.escape_ascii().to_string(), "");
    assert_eq!(output.stdout, b"got first\nsecond\n");
    assert_eq!(server.join().unwrap(), (*b"hello", b"bye\n".to_vec()));
}

/// `accept` of `enable -f` gives the descriptor and the address of a client, and nothing after
/// its time.
#[test]
fn accept_takes_a_connection() {
    // Nobody else listens at the port that was just free.
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let shell = Command::new(env!("CARGO_BIN_EXE_bash"))
        .args([
            "-c",
            "enable -f accept accept; accept -t 60 -b 127.0.0.1 -v fd -r from $1; echo $? $from; read -r line <&$fd; \
             echo \"got $line\"; echo pong >&$fd; exec {fd}>&-; \
             accept -t 0.1 -b 127.0.0.1 $1; echo $? ${ACCEPT_FD-none}",
            "bash",
            &port.to_string(),
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    stream.write_all(b"ping\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let output = shell.wait_with_output().unwrap();
    assert_eq!(answer, "pong\n");
    assert_eq!(output.stdout, b"0 127.0.0.1\ngot ping\n1 none\n");
}

/// As in the reference, the end of a child ends the wait of `accept` if it has a trap, whose action
/// runs after that.
#[test]
fn a_trapped_signal_ends_accept() {
    let output = Command::new(env!("CARGO_BIN_EXE_bash"))
        .args([
            "-c",
            "enable -f accept accept; trap 'echo child' CHLD; ACCEPT_FD=old; sleep 0.4 & \
             accept -b 127.0.0.1 -t 60 0; echo $? ${ACCEPT_FD-none}",
            "bash",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.stderr.escape_ascii().to_string(),
        "bash: line 1: accept: select failure: Interrupted system call\\n"
    );
    assert_eq!(output.stdout, b"child\n1 none\n");
}
