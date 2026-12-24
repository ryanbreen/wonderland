//! A closed output stops ftp quietly, as it does any filter in a pipeline.
#![forbid(unsafe_code)]
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::process::ExitStatusExt,
    process::{Command, Stdio},
};

#[test]
fn a_closed_output_ends_the_session_quietly() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = stream.try_clone().unwrap();
        out.write_all(b"220 ready\r\n").unwrap();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let reply: &[u8] = match line.as_str() {
                "SYST" => b"215 UNIX Type: L8\r\n",
                "PWD" => b"257 \"/\"\r\n",
                _ => b"200 done\r\n",
            };
            // ftp may be gone already.
            if out.write_all(reply).is_err() {
                break;
            }
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_ftp"))
        .args(["-n", "-v", "127.0.0.1", &port.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    while first != "Using binary mode to transfer files.\n" {
        first.clear();
        assert_ne!(out.read_line(&mut first).unwrap(), 0);
    }
    drop(out);
    // Both would write their answers. ftp may end before it reads them.
    let _ = child.stdin.take().unwrap().write_all(b"help\npwd\n");
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait().unwrap();
    server.join().unwrap();
    assert_eq!((status.signal(), err.as_str()), (Some(13), ""));
}
