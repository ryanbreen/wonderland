//! What needs a peer: Unix sockets, UDP checks, a proxy, and the options that
//! change what is sent.
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket},
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nc"));
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}
/// Run it with this input until it ends by itself.
fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = command(args).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}
/// A child that ends with the test.
struct Server(Child);
impl Server {
    fn new(args: &[&str]) -> Self {
        Self(command(args).spawn().unwrap())
    }
    /// Read exactly this much of its output.
    fn read(&mut self, n: usize) -> Vec<u8> {
        let mut got = vec![0; n];
        let out = self.0.stdout.as_mut().unwrap();
        out.read_exact(&mut got).unwrap();
        got
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
/// A short path, for a socket's name has little room.
struct Directory(PathBuf);
impl Directory {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(format!("/tmp/nct-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn appears(path: &str) {
    let end = Instant::now() + Duration::from_secs(5);
    while !Path::new(path).exists() {
        assert!(Instant::now() < end, "{path} did not appear");
        sleep(Duration::from_millis(10));
    }
}
fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

#[test]
fn a_unix_listener_serves_clients_in_turn() {
    let dir = Directory::new("stream");
    let path = dir.file("socket");
    let mut server = Server::new(&["-lkU", &path]);
    appears(&path);
    for word in [b"one\n", b"two\n"] {
        // The listener may bind a moment before it listens.
        let end = Instant::now() + Duration::from_secs(5);
        while !run(&["-NU", &path], word).status.success() {
            assert!(Instant::now() < end);
        }
        assert_eq!(server.read(4), word);
    }
}

#[test]
fn a_file_that_is_no_socket_stays() {
    let dir = Directory::new("file");
    let path = dir.file("text");
    fs::write(&path, "keep").unwrap();
    let out = run(&["-lU", &path], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), format!("nc: {path}: not a socket\n"));
    assert_eq!(fs::read(&path).unwrap(), b"keep");
}

#[test]
fn unix_packets_get_an_answer() {
    let dir = Directory::new("packet");
    let (path, own) = (dir.file("socket"), dir.file("own"));
    let peer = UnixDatagram::bind(&path).unwrap();
    for source in [Some(&own), None] {
        let mut args = vec!["-uU", "-W", "1"];
        args.extend(source.iter().flat_map(|own| ["-s", &own[..]]));
        args.push(&path);
        let mut client = Server::new(&args);
        client.0.stdin.take().unwrap().write_all(b"ask").unwrap();
        let mut buf = [0; 9];
        let (n, from) = peer.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"ask");
        let from = from.as_pathname().unwrap().to_owned();
        assert!(source.is_none_or(|own| from == Path::new(own)));
        peer.send_to(b"answer", &from).unwrap();
        assert_eq!(client.read(6), b"answer");
        assert!(client.0.wait().unwrap().success());
        // Its own temporary directory goes with it.
        assert_eq!(from.exists(), source.is_some());
    }
}

#[test]
fn line_ends_source_address_and_quit() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let own = {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        free.local_addr().unwrap()
    };
    let host = own.ip().to_string();
    let server = std::thread::spawn(move || {
        let (mut peer, from) = listener.accept().unwrap();
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        peer.write_all(b"late").unwrap();
        (from, got)
    });
    let own_port = own.port().to_string();
    let args = ["-C", "-q", "0", "-s", &host, "-p", &own_port, &host, &port];
    let out = run(&args, b"a\nb\r\nc");
    assert_eq!((text(&out.stdout), text(&out.stderr)), ("late", ""));
    assert_eq!(server.join().unwrap(), (own, b"a\r\nb\r\nc".to_vec()));
}

#[test]
fn udp_ports_open_and_closed() {
    let open = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let SocketAddr::V4(address) = open.local_addr().unwrap() else {
        panic!("an IPv4 address was asked for");
    };
    let (host, port) = (address.ip().to_string(), address.port().to_string());
    let args = ["-zu", "-w", "1", &host[..], &port];
    let out = run(&args, b"");
    let line = format!("Connection to {host} {port} port [udp/*] succeeded!\n");
    assert_eq!((text(&out.stderr), out.status.code()), (&line[..], Some(0)));
    drop(open);
    let out = run(&args, b"");
    assert_eq!((text(&out.stderr), out.status.code()), ("", Some(1)));
}

#[test]
fn a_proxy_opens_the_way_or_refuses() {
    for (answer, stdout, stderr) in [
        ("HTTP/1.1 200 Yes\r\nA: b\r\n\r\nhello", "hello", ""),
        (
            "HTTP/1.0 403 No\r\n\r\n",
            "",
            "nc: Proxy error: \"HTTP/1.0 403 No\"\n",
        ),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            while !got.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                peer.read_exact(&mut byte).unwrap();
                got.push(byte[0]);
            }
            peer.write_all(answer.as_bytes()).unwrap();
            got
        });
        let args = ["-dX", "connect", "-x", &address, "example.test", "99"];
        let out = run(&args, b"");
        assert_eq!((text(&out.stdout), text(&out.stderr)), (stdout, stderr));
        assert_eq!(out.status.success(), stderr.is_empty());
        assert_eq!(
            text(&server.join().unwrap()),
            "CONNECT example.test:99 HTTP/1.0\r\n\r\n"
        );
    }
}
