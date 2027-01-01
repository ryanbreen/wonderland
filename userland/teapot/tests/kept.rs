//! Connections to a server behind that stay for the next request, and a server that sends more than it
//! was asked for, or that closes one while a request is on its way.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const PAUSE: Duration = Duration::from_millis(100);

struct Server(Child, PathBuf);
impl Server {
    /// One process before the server at a port. It keeps its connections.
    fn new(name: &str, back: u16) -> (Self, u16) {
        let folder = std::env::temp_dir().join(format!("teapot-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        let port = port.unwrap().port();
        let text = format!(
            "daemon off; master_process off; pid pid; error_log error.log; events {{}}
            http {{ access_log off; client_body_temp_path b; proxy_temp_path p;
            upstream back {{ server 127.0.0.1:{back}; keepalive 4; }}
            server {{ listen 127.0.0.1:{port}; location = /other {{ return 200 other; }}
            location / {{ proxy_pass http://back; proxy_http_version 1.1;
            proxy_set_header Connection \"\"; }} }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
        let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-p")
            .arg(&folder)
            .args(["-c", "nginx.conf"])
            .stdin(Stdio::null())
            .spawn();
        let server = Self(server.unwrap(), folder);
        let begun = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(begun.elapsed() < Duration::from_secs(20), "the start");
            thread::sleep(Duration::from_millis(20));
        }
        (server, port)
    }
    fn signal(&self, name: &str) {
        let id = self.0.id().to_string();
        let kill = Command::new("kill").args([name, &id]).status();
        assert!(kill.unwrap().success());
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = fs::remove_dir_all(&self.1);
    }
}

fn read_head(stream: &mut TcpStream) -> Option<String> {
    let (mut head, mut byte) = (Vec::new(), [0]);
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    String::from_utf8(head).ok()
}
/// The code and the body of an answer on a connection that goes on.
fn answer(stream: &mut TcpStream) -> (u16, String) {
    let head = read_head(stream).expect("an answer");
    let size = head.split("Content-Length: ").nth(1).expect("a length");
    let size: usize = size.split("\r\n").next().unwrap().parse().unwrap();
    let mut body = vec![0; size];
    stream.read_exact(&mut body).unwrap();
    (
        head[9..12].parse().unwrap(),
        String::from_utf8(body).unwrap(),
    )
}
fn client(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
}
fn ask(stream: &mut TcpStream, method: &str, path: &str) {
    let text = format!("{method} {path} HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\n\r\n");
    stream.write_all(text.as_bytes()).unwrap();
}

/// What a server sends behind its answer is not the answer to another client, also where the worker has
/// not heard of it when that one asks.
#[test]
fn nobody_gets_what_comes_behind_an_answer() {
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let back = behind.local_addr().unwrap().port();
    let (more, waits) = mpsc::channel::<()>();
    thread::spawn(move || {
        let (mut first, _) = behind.accept().unwrap();
        read_head(&mut first);
        let text = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n1";
        first.write_all(text).unwrap();
        waits.recv().unwrap();
        let text = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsecret";
        first.write_all(text).unwrap();
        let (mut second, _) = behind.accept().unwrap();
        read_head(&mut second);
        let text = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n2";
        second.write_all(text).unwrap();
        // Both stay open until the test is over.
        let _ = waits.recv();
    });
    let (server, port) = Server::new("surplus", back);
    let (mut one, mut two) = (client(port), client(port));
    ask(&mut one, "GET", "/");
    assert_eq!(answer(&mut one), (200, "1".into()));
    ask(&mut two, "GET", "/other");
    assert_eq!(answer(&mut two), (200, "other".into()));
    // The process stands still, so that it hears of the client first, and then of the server.
    server.signal("-STOP");
    thread::sleep(PAUSE);
    ask(&mut two, "GET", "/");
    thread::sleep(PAUSE);
    more.send(()).unwrap();
    thread::sleep(PAUSE);
    server.signal("-CONT");
    assert_eq!(answer(&mut two), (200, "2".into()));
}

/// A server that closes a kept connection without an answer gets the same request once more, if that
/// does no harm. It may have done what the others ask for.
#[test]
fn what_goes_twice_to_a_server() {
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let back = behind.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let list = Arc::clone(&seen);
    thread::spawn(move || {
        // Each connection gets one answer, and ends with the next request.
        for mut stream in behind.incoming().flatten() {
            let list = Arc::clone(&list);
            thread::spawn(move || {
                for turn in 0..2 {
                    let Some(head) = read_head(&mut stream) else {
                        return;
                    };
                    let method = head.split(' ').next().unwrap().to_owned();
                    list.lock().unwrap().push(method);
                    if turn == 0 {
                        let text = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n1";
                        stream.write_all(text).unwrap();
                    }
                }
            });
        }
    });
    let (_server, port) = Server::new("twice", back);
    for (method, code, count) in [
        ("PROPFIND", 200, 2),
        ("PUT", 200, 2),
        ("MOVE", 502, 1),
        ("COPY", 502, 1),
        ("MKCOL", 502, 1),
        ("PROPPATCH", 502, 1),
        ("UNLOCK", 502, 1),
        ("POST", 502, 1),
        ("BREW", 502, 1),
    ] {
        // The one that is kept then had one request, also where this took two connections.
        let mut stream = client(port);
        ask(&mut stream, "GET", "/");
        assert_eq!(answer(&mut stream).0, 200);
        seen.lock().unwrap().clear();
        ask(&mut stream, method, "/");
        assert_eq!(answer(&mut stream).0, code, "{method}");
        let seen = seen.lock().unwrap();
        let found = seen.iter().filter(|own| *own == method).count();
        assert_eq!(found, count, "{method}: {seen:?}");
    }
}
