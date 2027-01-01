//! A whole session on a pipe, against a server in this process.
use std::{
    fs,
    io::Write,
    net::UdpSocket,
    process::{Command, Stdio},
    thread,
};

/// Answer this many requests. Each file has its own name as its text, and one that is sent is let go.
fn serve(requests: usize) -> (u16, thread::JoinHandle<Vec<String>>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let run = move || {
        let mut seen = Vec::new();
        let mut packet = [0; 600];
        while seen.len() < requests {
            let (n, client) = socket.recv_from(&mut packet).unwrap();
            let name = packet[2..n].split(|b| *b == 0).next().unwrap().to_vec();
            let own = UdpSocket::bind("127.0.0.1:0").unwrap();
            match packet[1] {
                1 => own.send_to(&[&[0, 3, 0, 1], name.as_slice()].concat(), client).unwrap(),
                _ => {
                    own.send_to(&[0, 4, 0, 0], client).unwrap();
                    own.recv_from(&mut packet).unwrap();
                    own.send_to(&[0, 4, 0, 1], client).unwrap()
                }
            };
            let kind = if packet[1] == 1 { "get" } else { "put" };
            seen.push(format!("{kind} {}", String::from_utf8(name).unwrap()));
        }
        seen
    };
    (port, thread::spawn(run))
}

#[test]
fn several_files_a_folder_and_a_trace() {
    let root = std::env::temp_dir().join(format!("tftp-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let (port, server) = serve(6);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tftp"))
        .args(["-R", "20000:40000", "127.0.0.1", &port.to_string()])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A host has an IPv6 address too, where nobody answers.
    let commands = "rex 1\nget a dir/b localhost:c\nlit\ng\nx:y\nput a b sub\ntr\nfoo\nt\n";
    child.stdin.take().unwrap().write_all(commands.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    assert_eq!(server.join().unwrap(), ["get a", "get dir/b", "get c", "get x:y", "put sub/a", "put sub/b"]);
    for (name, content) in [("a", "a"), ("b", "dir/b"), ("c", "c"), ("x:y", "x:y")] {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), content);
    }
    fs::remove_dir_all(&root).unwrap();
    let prompts = "tftp> tftp> tftp> Literal mode on.\ntftp> (files) tftp> tftp> Packet tracing on.\ntftp> tftp> tftp> ";
    assert_eq!(text(&out.stdout), prompts);
    assert_eq!(text(&out.stderr).lines().count(), 2);
    assert!(out.status.success());

    let (port, server) = serve(1);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tftp"))
        .args(["127.0.0.1", &port.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"trace\nget a /dev/null\nq\n").unwrap();
    let out = child.wait_with_output().unwrap();
    server.join().unwrap();
    let trace = "tftp> Packet tracing on.\ntftp> sent RRQ <file=a, mode=netascii>\nreceived DATA <block=1, 1 bytes>\ntftp> ";
    assert_eq!(text(&out.stdout), trace);
}
