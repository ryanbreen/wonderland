//! `/dev/tcp`, which needs somebody to answer. Refused and wrong addresses are
//! in the suite.
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::Command,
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
