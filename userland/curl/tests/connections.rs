//! Connections the suite's sandbox has no peer for: IPv6 loopback, Unix
//! sockets, and uploads that fill every buffer on the way.
use bu_http::h2::{self, hpack, Frame};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream},
    os::unix::net::UnixListener,
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
};

fn curl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_curl"))
        .args(["-q", "-sS", "-m", "10"])
        .args(args)
        .env_remove("http_proxy")
        .env_remove("all_proxy")
        .env_remove("ALL_PROXY")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Read one request, answer it, and return its lines.
fn answer<S: Read + Write>(stream: S) -> Vec<String> {
    let mut stream = BufReader::new(stream);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let line = line.trim_end().to_owned();
        if line.is_empty() {
            break;
        }
        lines.push(line);
    }
    stream
        .get_mut()
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n")
        .unwrap();
    lines
}

#[test]
fn an_ipv6_address_reaches_its_server_unless_only_ipv4_is_allowed() {
    let listener = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = thread::spawn(move || answer(listener.accept().unwrap().0));
    let url = format!("http://[::1]:{port}/six");
    let refused = curl(&["-4", &url]);
    assert_ne!(refused.status.code(), Some(0));
    assert!(refused.stdout.is_empty());
    let fetched = curl(&["-6", "-w", "%{remote_ip}", &url]);
    assert_eq!(fetched.stdout, b"ok\n::1", "{fetched:?}");
    let request = peer.join().unwrap();
    assert_eq!(request[0], "GET /six HTTP/1.1");
    assert_eq!(request[1], format!("Host: [::1]:{port}"));
}

#[test]
fn a_unix_socket_takes_the_place_of_the_address() {
    let path = std::env::temp_dir().join(format!("curl-unix-{}", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let peer: JoinHandle<_> = thread::spawn(move || answer(listener.accept().unwrap().0));
    let fetched = curl(&[
        "--unix-socket",
        path.to_str().unwrap(),
        "http://service.example.test/v1",
    ]);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(fetched.stdout, b"ok\n", "{fetched:?}");
    let request = peer.join().unwrap();
    assert_eq!(request[0], "GET /v1 HTTP/1.1");
    assert_eq!(request[1], "Host: service.example.test");
}

/// More than the buffers of both ends of a connection hold.
const LARGE: usize = 32 << 20;

/// Serve one connection of HTTP/2, whose windows are as large as they can be,
/// and return its URL.
fn serve(talk: impl FnOnce(TcpStream) + Send + 'static) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        stream.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
        let mut out = Vec::new();
        h2::frame(&mut out, h2::SETTINGS, 0, 0, &[0, 4, 127, 255, 255, 255]);
        const WINDOW_UPDATE: u8 = 8;
        h2::frame(&mut out, WINDOW_UPDATE, 0, 0, &[127, 255, 0, 0]);
        stream.write_all(&out).unwrap();
        while Frame::read(&mut stream).unwrap().kind != h2::HEADERS {}
        talk(stream);
    });
    (url, peer)
}
fn header(stream: &mut TcpStream) {
    let (mut block, mut out) = (Vec::new(), Vec::new());
    hpack::encode(&mut block, b":status", b"200");
    h2::headers(&mut out, 1, &block, false);
    stream.write_all(&out).unwrap();
}
fn upload(name: &str, body: &[u8], url: &str) -> Output {
    let path = std::env::temp_dir().join(format!("curl-{name}-{}", std::process::id()));
    std::fs::write(&path, body).unwrap();
    let data = format!("@{}", path.display());
    let done = curl(&["--http2-prior-knowledge", "--data-binary", &data, url]);
    std::fs::remove_file(&path).unwrap();
    done
}

/// The server sends each part back before it reads the next one.
#[test]
fn an_upload_does_not_wait_for_a_server_that_waits() {
    let (url, peer) = serve(|mut stream| {
        header(&mut stream);
        let (mut held, mut ended) = (Vec::new(), false);
        // The windows that the client opened before its request.
        let mut room = 10 << 20;
        while !(ended && held.is_empty()) {
            let next = Frame::read(&mut stream).unwrap();
            match next.kind {
                h2::DATA => {
                    held.extend(&next.payload);
                    ended = next.flags & h2::END != 0;
                }
                8 if next.stream == 0 => {
                    let more: [u8; 4] = next.payload[..].try_into().unwrap();
                    room += u32::from_be_bytes(more) as usize;
                }
                _ => {}
            }
            let ready: Vec<u8> = held.drain(..room.min(held.len())).collect();
            room -= ready.len();
            for part in ready.chunks(16384) {
                let mut out = Vec::new();
                h2::frame(&mut out, h2::DATA, 0, 1, part);
                stream.write_all(&out).unwrap();
            }
        }
        let mut out = Vec::new();
        h2::frame(&mut out, h2::DATA, h2::END, 1, &[]);
        stream.write_all(&out).unwrap();
        // Linux resets a connection that closes with something left to read.
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let body: Vec<u8> = (0..LARGE).map(|n| (n / 999) as u8).collect();
    let done = upload("echo", &body, &url);
    let error = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(0), "{error}");
    assert!(done.stdout == body);
    peer.join().unwrap();
}

/// The server has its reply before the body, and reads nothing more.
#[test]
fn a_reply_ends_an_upload() {
    let (leave, wait) = std::sync::mpsc::channel::<()>();
    let (url, peer) = serve(move |mut stream| {
        header(&mut stream);
        let mut out = Vec::new();
        h2::frame(&mut out, h2::DATA, h2::END, 1, b"enough");
        stream.write_all(&out).unwrap();
        let _ = wait.recv();
    });
    let done = upload("enough", &vec![7; LARGE], &url);
    assert_eq!(done.stdout, b"enough", "{done:?}");
    assert_eq!(done.status.code(), Some(0));
    drop(leave);
    peer.join().unwrap();
}

/// The same over HTTP/1.1. The request after it needs another connection, as
/// the server still waits for the rest of the body on the first.
#[test]
fn an_early_refusal_ends_an_upload() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut held = Vec::new();
        for interim in ["", "HTTP/1.1 103 Early Hints\r\nA: b\r\n\r\n"] {
            let mut stream = listener.accept().unwrap().0;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let reply = "HTTP/1.1 413 Large\r\nContent-Length: 4\r\n\r\nbig\n";
            stream.write_all(interim.as_bytes()).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            held.push(stream);
        }
        held
    });
    let path = std::env::temp_dir().join(format!("curl-refused-{}", std::process::id()));
    std::fs::write(&path, vec![b'x'; LARGE]).unwrap();
    let data = format!("@{}", path.display());
    let show = "%{http_code} %{num_connects}\\n";
    let done = curl(&[
        "-H",
        "Expect:",
        "--data-binary",
        &data,
        "-w",
        show,
        &url,
        &url,
    ]);
    std::fs::remove_file(&path).unwrap();
    let error = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(0), "{error}");
    assert_eq!(done.stdout, b"big\n413 1\nbig\n413 1\n");
    peer.join().unwrap();
}

/// A reply without a length can only end with its stream. The reference takes
/// what came for the whole reply, and has status 0.
#[test]
fn a_reset_does_not_end_a_reply() {
    let (url, peer) = serve(|mut stream| {
        header(&mut stream);
        let mut out = Vec::new();
        h2::frame(&mut out, h2::DATA, 0, 1, b"part");
        h2::frame(&mut out, h2::RST_STREAM, 0, 1, &[0; 4]);
        stream.write_all(&out).unwrap();
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let done = curl(&["--http2-prior-knowledge", &url]);
    assert_eq!(done.status.code(), Some(92));
    assert_eq!(done.stdout, b"part");
    let error = String::from_utf8(done.stderr).unwrap();
    assert!(error.contains("NO_ERROR"), "{error}");
    peer.join().unwrap();
}
