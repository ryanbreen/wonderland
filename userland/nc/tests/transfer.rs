//! What needs a peer: Unix sockets, UDP checks, a proxy, and the options that
//! change what is sent.
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::unix::net::{UnixDatagram, UnixStream},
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
            let got = request(&mut peer);
            peer.write_all(answer.as_bytes()).unwrap();
            got
        });
        let args = ["-dX", "connect", "-x", &address, "example.test", "99"];
        let out = run(&args, b"");
        assert_eq!((text(&out.stdout), text(&out.stderr)), (stdout, stderr));
        assert_eq!(out.status.success(), stderr.is_empty());
        assert_eq!(
            server.join().unwrap(),
            "CONNECT example.test:99 HTTP/1.0\r\n\r\n"
        );
    }
}

/// Take a request up to its empty line.
fn request(peer: &mut TcpStream) -> String {
    let mut got = Vec::new();
    while !got.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        peer.read_exact(&mut byte).unwrap();
        got.push(byte[0]);
    }
    String::from_utf8(got).unwrap()
}
#[test]
fn a_proxy_that_wants_a_login_gets_it_from_the_terminal() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let args = ["-dX", "connect", "-P", "me", "-x", &address, "example.test", "99"];
    let (mut master, slave) = bu_sys::process::terminal_pair().unwrap();
    let mut client = Command::new(env!("CARGO_BIN_EXE_nc"));
    client.args(args).stdin(Stdio::null()).stdout(slave).stderr(Stdio::piped());
    bu_sys::launch::new_session(&mut client, false);
    bu_sys::launch::controlling_stdout(&mut client);
    let client = client.spawn().unwrap();
    let first = "CONNECT example.test:99 HTTP/1.0\r\n";
    let mut shown = Vec::new();
    // The logins are me:no and me:yes, and the example of base64 is that of RFC 7617.
    for (login, answer) in [("", "407 No"), ("bWU6bm8=", "407 No"), ("bWU6eWVz", "200 Yes")] {
        let (mut peer, _) = listener.accept().unwrap();
        let header = format!("Proxy-Authorization: Basic {login}\r\n");
        let header = if login.is_empty() { "" } else { &header };
        assert_eq!(request(&mut peer), format!("{first}{header}\r\n"));
        peer.write_all(format!("HTTP/1.1 {answer}\r\n\r\n").as_bytes()).unwrap();
        if answer.starts_with("200") {
            peer.write_all(b"hello").unwrap();
            break;
        }
        while !shown.ends_with(b": ") {
            let mut byte = [0];
            master.read_exact(&mut byte).unwrap();
            shown.push(byte[0]);
        }
        let password: &[u8] = if login.is_empty() { b"no\n" } else { b"yes\n" };
        master.write_all(password).unwrap();
        shown.push(b'|');
    }
    let mut end = [0; 7];
    master.read_exact(&mut end).unwrap();
    shown.extend(end);
    let out = client.wait_with_output().unwrap();
    let prompt = format!("Proxy password for me@{}: ", Ipv4Addr::LOCALHOST);
    assert_eq!(text(&shown), format!("{prompt}|\r\n{prompt}|\r\nhello"));
    assert_eq!(text(&out.stderr), "Proxy authentication failed\n");
    assert!(out.status.success());
}
#[test]
fn a_connected_socket_is_handed_on() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (near, far) = UnixStream::pair().unwrap();
    let mut client = command(&["-F", "127.0.0.1", &port]);
    client.stdout(std::os::fd::OwnedFd::from(far));
    assert!(client.status().unwrap().success());
    let (n, file) = bu_sys::passing::receive_file(&near, &mut [1; 9]).unwrap();
    assert_eq!(n, 1);
    file.unwrap().write_all(b"by hand").unwrap();
    let mut got = String::new();
    listener.accept().unwrap().0.read_to_string(&mut got).unwrap();
    assert_eq!(got, "by hand");
}

// -w limits the connection to the proxy, but not the proxy's own work.
#[test]
fn a_slow_proxy_is_not_given_up() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        sleep(Duration::from_millis(1300));
        peer.write_all(b"HTTP/1.0 200 OK\r\n\r\nhello").unwrap();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        // Read the request, for a close without that is a reset.
        peer.read_to_end(&mut Vec::new()).unwrap();
    });
    let args = ["-w1", "-X", "connect", "-x", &address, "192.0.2.1", "99"];
    let out = run(&args, b"");
    assert_eq!((text(&out.stdout), text(&out.stderr)), ("hello", ""));
    assert!(out.status.success());
    server.join().unwrap();
}

// The hosts file gives localhost an IPv6 address, which comes first.
#[test]
fn a_source_address_chooses_the_version() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let host = Ipv4Addr::LOCALHOST.to_string();
    assert!(run(&["-z", "-s", &host, "localhost", &port], b"")
        .status
        .success());
    let out = run(&["-z", "-s", "::1", &host, &port], b"");
    let line = "nc: getaddrinfo: Address family for hostname not supported\n";
    assert_eq!((text(&out.stderr), out.status.code()), (line, Some(1)));
}

#[test]
fn a_reset_is_a_failure() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.write_all(b"part").unwrap();
        // Input that nobody has read makes the close a reset.
        peer.peek(&mut [0]).unwrap();
    });
    let (host, port) = (address.ip().to_string(), address.port().to_string());
    let out = run(&[&host, &port], b"ask");
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "nc: Connection reset by peer\n");
}

#[test]
fn an_ipv6_listener_has_no_ipv4_clients() {
    let mut child = command(&["-6lv", "0"]).spawn().unwrap();
    let mut line = Vec::new();
    let err = child.stderr.as_mut().unwrap();
    while !line.ends_with(b"\n") {
        let mut byte = [0];
        err.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
    }
    let _server = Server(child);
    let port: u16 = text(&line)
        .trim_end()
        .rsplit(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    assert!(TcpStream::connect((Ipv6Addr::LOCALHOST, port)).is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn a_client_without_a_file_gets_an_answer() {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    let dir = Directory::new("abstract");
    let path = dir.file("socket");
    let mut server = Server::new(&["-luU", &path]);
    appears(&path);
    let name = format!("nct-{}", std::process::id());
    let own = SocketAddr::from_abstract_name(name).unwrap();
    let client = UnixDatagram::bind_addr(&own).unwrap();
    client.send_to(b"ask", &path).unwrap();
    assert_eq!(server.read(3), b"ask");
    server
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"answer")
        .unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0; 9];
    assert_eq!(client.recv(&mut buf).unwrap(), 6);
}
