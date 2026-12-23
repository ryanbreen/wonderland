//! tcpsvd, udpsvd, dnsd, and fakeidentd on loopback, at ports the kernel
//! picks, each as a link to the multicall binary.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream, UdpSocket},
    os::unix::fs::symlink,
    path::PathBuf,
    process::{Child, ChildStderr, Command, Stdio},
    time::Duration,
};

struct Server {
    dir: PathBuf,
    child: Child,
    log: BufReader<ChildStderr>,
    address: String,
}

fn command(test: &str, name: &str) -> (PathBuf, Command) {
    let dir = std::env::temp_dir().join(format!("bu-{test}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    symlink(env!("CARGO_BIN_EXE_bu"), dir.join(name)).unwrap();
    let mut cmd = Command::new(dir.join(name));
    cmd.current_dir(&dir).stderr(Stdio::piped());
    (dir, cmd)
}

impl Server {
    /// Start a server, and read where it listens from its first line.
    fn new(test: &str, name: &str, args: &[&str]) -> Self {
        let (dir, mut cmd) = command(test, name);
        fs::write(dir.join("hosts"), "host.example 127.0.0.7\n").unwrap();
        cmd.env("TCPREMOTEHOST", "stale")
            .env("UDPREMOTEHOST", "stale");
        let mut child = cmd.args(args).spawn().unwrap();
        let mut log = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        log.read_line(&mut line).unwrap();
        let mut words = line.split([' ', ',', '\n']);
        let address = words
            .find(|word| word.starts_with("127.0.0.1:"))
            .expect(&line);
        let address = address.into();
        Self {
            dir,
            child,
            log,
            address,
        }
    }
    fn line(&mut self) -> String {
        let mut line = String::new();
        self.log.read_line(&mut line).unwrap();
        line.trim_end().into()
    }
    fn connect(&self) -> TcpStream {
        TcpStream::connect(&self.address).unwrap()
    }
    fn socket(&self) -> UdpSocket {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        socket.connect(&self.address).unwrap();
        socket
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn rest(mut stream: &TcpStream) -> String {
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn a_program_for_each_connection() {
    let show = "echo $PROTO $TCPLOCALADDR $TCPREMOTEADDR $TCPCONCURRENCY [$TCPREMOTEHOST]; read a; echo got $a; exit 3";
    let args = ["-v", "-C", "2:busy\n", "127.0.0.1", "0", "sh", "-c", show];
    let mut server = Server::new("tcp", "tcpsvd", &args);
    let greet = |stream: &TcpStream, count: u32| {
        let mut line = String::new();
        BufReader::with_capacity(1, stream)
            .read_line(&mut line)
            .unwrap();
        let peer = stream.local_addr().unwrap();
        assert_eq!(line, format!("TCP {} {peer} {count} []\n", server.address));
    };
    let first = server.connect();
    greet(&first, 1);
    let second = server.connect();
    greet(&second, 2);
    assert_eq!(rest(&server.connect()), "busy\n");
    (&first).write_all(b"one\n").unwrap();
    (&second).write_all(b"two\n").unwrap();
    assert_eq!(
        (rest(&first), rest(&second)),
        ("got one\n".into(), "got two\n".into())
    );
    // The end of both programs makes room again.
    let mut ended = 0;
    while ended < 2 {
        ended += usize::from(server.line().ends_with(" exit 3"));
    }
    let third = server.connect();
    let mut byte = [0];
    (&third).read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"T");
}

#[test]
fn one_program_at_a_time() {
    let mut server = Server::new("one", "tcpsvd", &["-v", "-c1", "127.0.0.1", "0", "cat"]);
    let (first, second) = (server.connect(), server.connect());
    (&second).write_all(b"second").unwrap();
    second.shutdown(Shutdown::Write).unwrap();
    (&first).write_all(b"first").unwrap();
    first.shutdown(Shutdown::Write).unwrap();
    assert_eq!(
        (rest(&first), rest(&second)),
        ("first".into(), "second".into())
    );
    let lines: Vec<String> = (0..4).map(|_| server.line()).collect();
    let words = lines.iter().map(|line| line.split(' ').nth(1).unwrap());
    assert_eq!(
        words.collect::<Vec<_>>(),
        ["start", "end", "start", "end"],
        "{lines:?}"
    );
}

#[test]
fn a_program_for_each_datagram_peer() {
    // Each program answers its own peer, twice, and reads nobody else's. A
    // datagram has no end of file, so timeout ends the programs.
    let bu = env!("CARGO_BIN_EXE_bu");
    let program = format!("echo $PROTO $UDPREMOTEADDR; exec '{bu}' timeout 9 '{bu}' cat");
    let server = Server::new(
        "udp",
        "udpsvd",
        &["-v", "127.0.0.1", "0", "sh", "-c", &program],
    );
    let peers = [server.socket(), server.socket()];
    let receive = |socket: &UdpSocket| {
        let mut data = [0; 99];
        let n = socket.recv(&mut data).unwrap();
        String::from_utf8(data[..n].to_vec()).unwrap()
    };
    for (peer, text) in peers.iter().zip(["a1", "b1"]) {
        peer.send(text.as_bytes()).unwrap();
        let address = peer.local_addr().unwrap();
        assert_eq!(receive(peer), format!("UDP {address}\n"));
        assert_eq!(receive(peer), text);
    }
    for (peer, text) in peers.iter().zip(["a2", "b2"]) {
        peer.send(text.as_bytes()).unwrap();
        assert_eq!(receive(peer), text);
    }
}

#[test]
fn names() {
    let server = Server::new(
        "dns",
        "dnsd",
        &["-c", "hosts", "-i", "127.0.0.1", "-p", "0"],
    );
    let socket = server.socket();
    let query = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x04host\x07example\0\0\x01\0\x01";
    socket.send(query).unwrap();
    let mut reply = [0; 512];
    let n = socket.recv(&mut reply).unwrap();
    assert_eq!(
        (&reply[..2], &reply[n - 4..n]),
        (&query[..2], &[127, 0, 0, 7][..])
    );
}

#[test]
fn idents() {
    let server = Server::new("ident", "fakeidentd", &["-f", "-b", "127.0.0.1:0", "joe"]);
    let stream = server.connect();
    (&stream).write_all(b"6193, 23\r\n").unwrap();
    assert_eq!(rest(&stream), "6193, 23 : USERID : UNIX : joe\r\n");
}

/// A server that leaves the terminal still says why it can't start.
#[test]
fn a_port_in_use() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = taken.local_addr().unwrap().to_string();
    for (name, option) in [("fakeidentd", "-b"), ("httpd", "-p")] {
        let (dir, mut cmd) = command(&format!("taken-{name}"), name);
        let out = cmd.args([option, &address]).output().unwrap();
        fs::remove_dir_all(dir).unwrap();
        let text = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(text, format!("{name}: bind: Address already in use\n"));
    }
}
