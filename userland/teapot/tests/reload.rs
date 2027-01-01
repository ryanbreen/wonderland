//! Reloads: one to fewer sockets, and one that fails. A socket that stays open in any process
//! still takes clients, and they then wait for an answer that nobody gives. And clients that no
//! shell has: one that sends on over TLS though the server refuses its upload, and one of HTTP/2
//! that takes a while to read. And a worker that is killed. And two requests to another server
//! that no shell sends: one that becomes a conversation, and one whose body stops for a moment
//! when exactly the buffer is full. And requests that could reach such a server as two, or
//! without their body. And one whose large body goes to two servers. And name servers that do not answer or cannot be asked, and names that
//! would add a line to a request. And clients that leave while a server answers, or that ask for
//! something else while a copy of their request is on its way. And variables that need themselves,
//! and a cache whose body the client has in another coding. And an application that speaks FastCGI.
//! And a gRPC server that talks while the client does.
//! And clients that write files, and files that change while they go out in slices. And answers that
//! become files. And servers that ask for certificates, what a responder says of those, and bodies in
//! parts.
use bu_tls::{
    server::{self, Site, Sites},
    Client, Identity, Piece, Session, Settings, Status, Trust, Version, Watch,
};
use std::{
    cell::RefCell,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// One test at a time, since each takes ports that are free for the moment.
static TURN: Mutex<()> = Mutex::new(());

struct Server(Child);
impl Server {
    /// Start one with nginx.conf of a folder.
    fn new(folder: &Path) -> Self {
        let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-p")
            .arg(folder)
            .arg("-c")
            .arg(folder.join("nginx.conf"))
            // The paths of Unix sockets begin there.
            .current_dir(folder)
            .stdin(Stdio::null())
            .spawn();
        Self(server.unwrap())
    }
    fn reload(&self) {
        let pid = self.0.id().to_string();
        let sent = Command::new("kill").args(["-HUP", &pid]).status();
        assert!(sent.unwrap().success());
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

/// Ports that nobody has.
fn ports<const N: usize>() -> [u16; N] {
    let sockets = [0; N].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    sockets.map(|socket| socket.local_addr().unwrap().port())
}
/// The body of an answer, or nothing where no connection comes about.
fn ask(port: u16) -> Option<String> {
    let answer = ask_for(port, "/", "")?;
    Some(answer.rsplit("\r\n\r\n").next().unwrap().into())
}
/// An answer, for a request with more fields.
fn ask_for(port: u16, path: &str, fields: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.0\r\n{fields}\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    Some(answer)
}
fn wait_for(what: &str, is_so: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn sockets_that_a_reload_drops_are_closed() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-reload-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port, other] = ports();
    let configure = |workers: u8, more: &str, text: &str| {
        let text = format!(
            "daemon off; pid pid; error_log error.log; worker_processes {workers}; events {{}}
            http {{ access_log off; server {{ listen 127.0.0.1:{port} reuseport; {more} return 200 {text}; }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
    };
    configure(4, &format!("listen 127.0.0.1:{other};"), "old");
    let server = Server::new(&folder);
    wait_for("the start", || ask(other).as_deref() == Some("old"));
    configure(1, "", "new");
    server.reload();
    // The old workers close theirs a moment after the new one serves.
    wait_for("the end of the other listener", || ask(other).is_none());
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..40 {
        assert_eq!(ask(port).as_deref(), Some("new"));
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The name of a Unix socket that a failed reload left there would keep all later ones from
/// that address.
#[test]
fn a_reload_that_fails_leaves_nothing_behind() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-failed-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let configure = |more: &str, pid: &str| {
        let text = format!(
            "daemon off; pid {pid}; error_log error.log; {more} events {{}} http {{ access_log off;
            server {{ listen 127.0.0.1:{port}; listen unix:socket; return 200 up; }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
    };
    let has_said = |text: &str| {
        let log = fs::read_to_string(folder.join("error.log"));
        log.is_ok_and(|log| log.contains(text))
    };
    let is_there = |name: &str| fs::symlink_metadata(folder.join(name)).is_ok();
    // No worker can begin in a folder that is not there.
    configure("working_directory /nowhere;", "pid");
    let server = Server::new(&folder);
    wait_for("the end of the workers", || {
        has_said("all addresses are closed")
    });
    configure("working_directory /nowhere/else;", "other");
    server.reload();
    wait_for("the failure", || {
        has_said("going on with the old configuration")
    });
    wait_for("the end of what it made", || {
        !is_there("socket") && !is_there("other")
    });
    assert!(is_there("pid"));
    configure("", "other");
    server.reload();
    wait_for("the reload", || ask(port).as_deref() == Some("up"));
    wait_for("the end of the old pid file", || !is_there("pid"));
    assert!(is_there("socket") && is_there("other"));
    drop(server);
    assert!(!is_there("socket") && !is_there("other"));
    fs::remove_dir_all(folder).unwrap();
}

/// A connection that closed while the client still sends would be reset, and the client could
/// lose the answer.
#[test]
fn an_upload_that_is_too_large_gets_its_answer() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-upload-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        ssl_certificate one.pem; ssl_certificate_key one.key; client_max_body_size 10;
        server {{ listen 127.0.0.1:{port} ssl; location / {{ return 200 up; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let certificate = include_bytes!("../../batteries/web-server/input/one.pem");
    let key = include_bytes!("../../batteries/web-server/input/one.key");
    fs::write(folder.join("one.pem"), certificate).unwrap();
    fs::write(folder.join("one.key"), key).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let settings = Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(stream, b"one.test", &settings).unwrap();
    client
        .write_all(b"POST / HTTP/1.1\r\nHost: one.test\r\nContent-Length: 4000000\r\n\r\n")
        .unwrap();
    client.flush().unwrap();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(20));
        client
            .write_all(&[b'x'; 50_000])
            .expect("an open connection");
        client.flush().expect("an open connection");
    }
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 413 "));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// What went out has to make room for more, also where nothing new could begin before.
#[test]
fn answers_go_on_for_a_client_that_was_slow() {
    const SIZE: usize = 4_000_000;
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-slow-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        server {{ listen 127.0.0.1:{port}; root .; }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    fs::write(folder.join("big"), vec![7; SIZE]).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut input = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    // Windows for all of it: of each stream, and of the connection.
    input.extend(b"\0\0\x06\x04\0\0\0\0\0\0\x04\x7f\xff\xff\xff");
    input.extend(b"\0\0\x04\x08\0\0\0\0\0\x7f\0\0\0");
    for id in [1, 3, 5] {
        input.extend(b"\0\0\x0b\x01\x05\0\0\0");
        input.extend([id, 0x82, 0x86, 0x04, 4]);
        input.extend(b"/big\x41\x01h");
    }
    stream.write_all(&input).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (mut size, mut ended) = (0, 0);
    while ended < 3 {
        let mut head = [0; 9];
        stream.read_exact(&mut head).expect("a frame");
        let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
        stream.read_exact(&mut body).expect("a whole frame");
        if head[3] == 0 {
            size += body.len();
            ended += head[4] & 1;
        }
    }
    assert_eq!(size, 3 * SIZE);
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A worker that is killed can take nothing back itself. And the page for a range that is not
/// there is an answer like others, which `limit_req` lets wait.
#[test]
fn limits_of_a_worker_that_is_killed_and_of_a_page() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-limits-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        limit_conn_zone $server_port zone=clients:1m;
        limit_req_zone $server_port zone=pages:1m rate=5r/s;
        server {{ listen 127.0.0.1:{port}; root .; location = /pid {{ return 200 $pid; }}
        location = /big {{ limit_conn clients 1; error_page 416 /page; }}
        location = /page {{ limit_req zone=pages burst=9; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    fs::write(folder.join("big"), vec![7; 30_000_000]).unwrap();
    fs::write(folder.join("page"), "no such part").unwrap();
    let server = Server::new(&folder);
    let get = |path: &str, fields: &str| ask_for(port, path, fields).unwrap_or_default();
    wait_for("the start", || get("/pid", "").contains(" 200 "));
    for _ in 0..3 {
        let answer = get("/big", "Range: bytes=30000000-\r\n");
        assert!(answer.contains(" 416 ") && answer.ends_with("no such part"));
    }
    let mut first = TcpStream::connect(("127.0.0.1", port)).unwrap();
    first.write_all(b"GET /big HTTP/1.0\r\n\r\n").unwrap();
    first.read_exact(&mut [0; 100]).unwrap();
    let start = "Range: bytes=0-0\r\n";
    assert!(get("/big", start).contains(" 503 "));
    let pid = get("/pid", "");
    let pid = pid.rsplit("\r\n").next().unwrap();
    let killed = Command::new("kill").args(["-KILL", pid]).status();
    assert!(killed.unwrap().success());
    wait_for("another worker", || get("/big", start).contains(" 206 "));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_server_behind_gets_a_conversation_and_a_body_that_fills_the_buffer() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-proxy-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = behind.local_addr().unwrap();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; client_body_buffer_size 8k;
        server {{ listen 127.0.0.1:{port}; location / {{ proxy_pass http://{to};
        proxy_http_version 1.1; proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $http_upgrade; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let connect = || TcpStream::connect(("127.0.0.1", port));
    wait_for("the start", || connect().is_ok());
    let limit = Some(Duration::from_secs(10));
    let head = |stream: &mut TcpStream| {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        String::from_utf8(head).unwrap()
    };

    let mut client = connect().unwrap();
    client.set_read_timeout(limit).unwrap();
    let fields = "Host: x\r\nConnection: Upgrade\r\nUpgrade: echo\r\n";
    // What follows the request at once belongs to the conversation too.
    write!(client, "GET /talk HTTP/1.1\r\n{fields}\r\nfirst").unwrap();
    let (mut other, _) = behind.accept().unwrap();
    other.set_read_timeout(limit).unwrap();
    assert!(head(&mut other).contains("\r\nUpgrade: echo\r\n"));
    let fields = "Connection: Upgrade\r\nUpgrade: echo\r\n";
    write!(
        other,
        "HTTP/1.1 101 Switching Protocols\r\n{fields}\r\nhello"
    )
    .unwrap();
    let answer = head(&mut client);
    assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
    let mut five = [0; 5];
    client.read_exact(&mut five).unwrap();
    assert_eq!(&five, b"hello");
    other.read_exact(&mut five).unwrap();
    assert_eq!(&five, b"first");
    client.write_all(b"later").unwrap();
    other.read_exact(&mut five).unwrap();
    assert_eq!(&five, b"later");
    drop(other);
    assert_eq!(client.read(&mut five).unwrap(), 0);

    let mut client = connect().unwrap();
    client.set_read_timeout(limit).unwrap();
    let fields = "Host: x\r\nConnection: Upgrade\r\nUpgrade: echo\r\n";
    write!(client, "GET /talk HTTP/1.1\r\n{fields}\r\n").unwrap();
    let (mut other, _) = behind.accept().unwrap();
    head(&mut other);
    let fields = "Connection: Upgrade\r\nUpgrade: h2c\r\n";
    write!(other, "HTTP/1.1 101 Switching Protocols\r\n{fields}\r\n").unwrap();
    let answer = head(&mut client);
    assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");

    let mut client = connect().unwrap();
    client.set_read_timeout(limit).unwrap();
    let body = [b'x'; 8192];
    write!(
        client,
        "POST /up HTTP/1.1\r\nHost: x\r\nContent-Length: 16384\r\n\r\n"
    )
    .unwrap();
    client.write_all(&body).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    client.write_all(&body).unwrap();
    let (mut other, _) = behind.accept().unwrap();
    other.set_read_timeout(limit).unwrap();
    assert!(head(&mut other).starts_with("POST /up HTTP/1.1\r\n"));
    let mut whole = vec![0; 16384];
    other.read_exact(&mut whole).unwrap();
    assert!(whole.iter().all(|&byte| byte == b'x'));
    write!(other, "HTTP/1.1 204 No Content\r\n\r\n").unwrap();
    assert!(head(&mut client).starts_with("HTTP/1.1 204 "));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A client of HTTP/2 sends only what it has room for, so it needs more once all of that is in
/// memory and just fits there.
#[test]
fn an_upload_over_http_2_gets_room_when_the_memory_is_full() {
    const SIZE: usize = 1 << 18;
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-room-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        client_body_temp_path bodies; proxy_temp_path answers;
        client_body_buffer_size 256k; http2_body_preread_size 256k;
        server {{ listen 127.0.0.1:{port}; location / {{ proxy_pass http://127.0.0.1:1; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let connect = || TcpStream::connect(("127.0.0.1", port));
    wait_for("the start", || connect().is_ok());
    let mut stream = connect().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut input = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".to_vec();
    // POST / for the host x, and as much of its body as the window has room for.
    input.extend(b"\0\0\x06\x01\x04\0\0\0\x01\x83\x86\x84\x41\x01x");
    for _ in 0..SIZE >> 14 {
        input.extend(b"\0\x40\0\0\0\0\0\0\x01");
        input.extend([b'x'; 1 << 14]);
    }
    stream.write_all(&input).unwrap();
    loop {
        let mut head = [0; 9];
        stream.read_exact(&mut head).expect("more room");
        let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
        stream.read_exact(&mut body).expect("a whole frame");
        // WINDOW_UPDATE for the request.
        if head[3] == 8 && head[8] == 1 {
            break;
        }
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// Without a folder for them, only a large body would fail, long after the start.
#[test]
fn the_folder_for_bodies_has_to_be_there() {
    if Path::new("/var/lib/nginx").exists() {
        return;
    }
    let _turn = TURN.lock();
    let [port] = ports();
    let folder = std::env::temp_dir().join(format!("teapot-folder-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let check = |place: &str| {
        let text = format!(
            "pid pid; error_log error.log; events {{}} http {{ access_log off;
            server {{ listen 127.0.0.1:{port}; location / {{ {place} }} }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-t")
            .arg("-p")
            .arg(&folder)
            .arg("-c")
            .arg(folder.join("nginx.conf"))
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let pass = "proxy_pass http://127.0.0.1:1;";
    let (is_right, text) = check(pass);
    let has_said = text.contains("mkdir() \"/var/lib/nginx/body\" failed");
    assert!(!is_right && has_said, "{text}");
    let (is_right, text) = check(&format!("{pass} client_body_temp_path bodies;"));
    let has_said = text.contains("mkdir() \"/var/lib/nginx/proxy\" failed");
    assert!(!is_right && has_said, "{text}");
    // Nothing goes to a file here.
    let streams = "proxy_http_version 1.1; proxy_request_buffering off;";
    let (is_right, text) = check(&format!("{pass} {streams} proxy_max_temp_file_size 0;"));
    assert!(is_right, "{text}");
    let (is_right, text) = check("return 204;");
    assert!(is_right, "{text}");
    fs::remove_dir_all(folder).unwrap();
}

/// What comes in between a request and its body, or in place of an answer, must not let a client
/// make two requests of one, or have a server take an upload for an empty one.
#[test]
fn a_server_behind_gets_requests_whole() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-whole-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = behind.local_addr().unwrap();
    behind.set_nonblocking(true).unwrap();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        limit_req_zone $server_port zone=slow:1m rate=2r/s; client_max_body_size 1k;
        client_body_temp_path bodies; proxy_temp_path answers; proxy_set_header Host x;
        proxy_http_version 1.1; map $upstream_addr $turns {{ '' GET; default PUT; }}
        map $request_body $patches {{ hello PATCH; default POST; }}
        server {{ listen 127.0.0.1:{port}; root .; error_page 400 413 /page;
        location / {{ proxy_pass http://{to}; }}
        location /files {{ try_files $uri /app?q=$uri; }}
        location /slow {{ limit_req zone=slow burst=9; proxy_pass http://{to}; }}
        location /through {{ proxy_request_buffering off; error_page 502 = @other;
        proxy_pass http://{to}; }}
        location /small {{ client_max_body_size 5; error_page 413 = @other; }}
        location /wrong {{ return 400; error_page 400 = @other; }}
        location /files/ {{ alias ./; error_page 416 = @post; }}
        location @post {{ proxy_method POST; proxy_pass http://{to}; }}
        location /turns {{ client_max_body_size 5; error_page 413 = @turns; }}
        location @turns {{ proxy_method $turns; proxy_pass http://{to}; }}
        location /patches {{ proxy_method $patches; proxy_pass http://{to}; }}
        location @other {{ proxy_pass http://{to}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let connect = || TcpStream::connect(("127.0.0.1", port));
    wait_for("the start", || connect().is_ok());
    let pause = || std::thread::sleep(Duration::from_millis(100));
    // Send the parts of a request, and see what the server behind gets before it answers, or
    // before it closes the connection.
    let send = |parts: &[&[u8]], answer: &[u8]| {
        let mut client = connect().unwrap();
        for part in parts {
            client.write_all(part).unwrap();
            pause();
        }
        let start = Instant::now();
        let mut other = loop {
            match behind.accept() {
                Ok((other, _)) => break other,
                Err(_) => assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "no request for {}",
                    parts[0].escape_ascii()
                ),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        other.set_nonblocking(false).unwrap();
        other
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let (mut got, mut room) = (Vec::new(), [0; 4096]);
        while let Ok(count @ 1..) = other.read(&mut room) {
            got.extend(&room[..count]);
        }
        other.write_all(answer).unwrap();
        (client, String::from_utf8(got).unwrap())
    };
    let ok = b"HTTP/1.1 204 No Content\r\n\r\n";
    let head = "HTTP/1.1\r\nHost: x\r\nConnection: close\r\n";

    let path = "/files%20HTTP/1.1%0D%0A%0D%0AGET%20/x";
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
    let (_, got) = send(&[request.as_bytes()], ok);
    assert_eq!(got, format!("GET /app?q={path} {head}\r\n"));

    // The body comes while limit_req lets the second one wait.
    let start = "PUT /slow HTTP/1.1\r\nHost: x\r\n";
    for (fields, body) in [
        ("Content-Length: 5\r\n", "hello"),
        ("Transfer-Encoding: chunked\r\n", "5\r\nhello\r\n0\r\n\r\n"),
    ] {
        send(&[b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n"], ok);
        let first = format!("{start}{fields}\r\n");
        let (_, got) = send(&[first.as_bytes(), body.as_bytes()], ok);
        assert_eq!(
            got,
            format!("PUT /slow {head}Content-Length: 5\r\n\r\nhello")
        );
    }

    // The page for a request that is wrong, or too large, is for one without a body.
    for wrong in ["5\r\nX : y", "1000000000000"] {
        let request = format!(
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: {wrong}\r\n\r\nhelloGET /x HTTP/1.1\r\n"
        );
        let (_, got) = send(&[request.as_bytes()], ok);
        assert_eq!(got, format!("GET /page {head}\r\n"));
    }

    // Nobody has the first part of this body any more once its server is gone.
    let request = b"PUT /through HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nhello";
    let (mut client, got) = send(&[request], b"");
    let fields = "Content-Length: 10\r\n\r\nhello";
    assert_eq!(got, format!("PUT /through {head}{fields}"));
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut answer = [0; 13];
    client.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 502 ");
    assert!(behind.accept().is_err(), "a request without its body");

    // A server that has the page for a body that is too large would store an empty one.
    let mut client = connect().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let request = b"PUT /small HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nhellohello";
    client.write_all(request).unwrap();
    client.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 413 ");
    assert!(behind.accept().is_err(), "a request without its body");
    // One that is refused with its body still there is whole.
    let request = b"PUT /wrong HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello";
    let (_, got) = send(&[request], ok);
    assert_eq!(
        got,
        format!("PUT /wrong {head}Content-Length: 5\r\n\r\nhello")
    );

    // A body of no bytes cannot be lost, so what comes for a bad range can use any method.
    let request =
        b"GET /files/pid HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nRange: bytes=99-\r\n\r\n";
    let (_, got) = send(&[request], ok);
    assert!(got.starts_with("POST /files/pid HTTP/1.1\r\n"), "{got}");
    // The method of the check is that of the request, whatever proxy_method says a second time.
    let request = b"POST /turns HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nhello";
    let (_, got) = send(&[request], ok);
    assert_eq!(got, format!("GET /turns {head}\r\n"));
    // Where the body is whole, it has a say in the method, even if it comes later.
    let request = b"POST /patches HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n";
    let (_, got) = send(&[request, b"hello"], ok);
    assert!(got.starts_with("PATCH /patches HTTP/1.1\r\n"), "{got}");

    // Two fields of cookies in frames, and an empty SETTINGS frame ahead of them.
    let mut frames = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".to_vec();
    frames.extend(b"\0\0\x12\x01\x05\0\0\0\x01\x82\x86\x84\x41\x01x");
    frames.extend(b"\x0f\x11\x03a=1\x0f\x11\x03b=2");
    let (_, got) = send(&[&frames], ok);
    assert_eq!(got, format!("GET / {head}cookie: a=1; b=2\r\n\r\n"));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The system sends a body from its file to one server that leaves in the middle of it, and then
/// to the next one from its beginning.
#[test]
fn an_upload_in_a_file_is_whole_for_the_second_server() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-upload-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let servers = [0; 2].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let [first, second] = [0, 1].map(|at: usize| servers[at].local_addr().unwrap());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_max_body_size 0; client_body_temp_path bodies; proxy_temp_path answers;
        sendfile on; upstream two {{ server {first}; server {second} backup; }}
        server {{ listen 127.0.0.1:{port}; location / {{ proxy_pass http://two; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let body: Vec<u8> = (0..1_000_000u32).flat_map(u32::to_le_bytes).collect();
    let [one, two] = servers;
    std::thread::spawn(move || {
        let (mut client, _) = one.accept().unwrap();
        client.read_exact(&mut [0; 100_000]).unwrap();
    });
    let size = body.len();
    let taken = std::thread::spawn(move || {
        let (mut client, _) = two.accept().unwrap();
        let mut got = Vec::new();
        let mut room = [0; 1 << 16];
        let end = |got: &[u8]| got.windows(4).position(|part| part == b"\r\n\r\n");
        let mut head = None;
        while head.is_none_or(|head| got.len() < head + size) {
            match client.read(&mut room).unwrap() {
                0 => break,
                count => got.extend(&room[..count]),
            }
            head = head.or_else(|| Some(end(&got)? + 4));
        }
        client
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .unwrap();
        got.split_off(head.unwrap())
    });
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        client,
        "PUT / HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n"
    )
    .unwrap();
    client.write_all(&body).unwrap();
    let mut answer = [0; 13];
    client.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 204 ");
    assert!(taken.join().unwrap() == body, "another body");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A connection to a server that nobody checked, or its session, is not for a location that wants
/// the server checked. The original shares both. And a session with one certificate of this side
/// is not for the next one in the same file.
#[test]
fn a_server_that_was_not_checked_is_checked_where_it_has_to_be() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-checked-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let input = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");
    let copy = |from: &str, to: &str| {
        for kind in ["pem", "key"] {
            let from = Path::new(input).join(format!("{from}.{kind}"));
            fs::copy(from, folder.join(format!("{to}.{kind}"))).unwrap();
        }
    };
    copy("one", "one");
    copy("two", "two");
    for version in ["TLSv1", "TLSv1.1", "TLSv1.2", "TLSv1.3"] {
        let [port, behind] = ports();
        let level = match version {
            "TLSv1" | "TLSv1.1" => "ssl_ciphers DEFAULT:@SECLEVEL=0;",
            _ => "",
        };
        let theirs = level.replace("ssl_", "proxy_ssl_");
        let text = format!(
            "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
            ssl_protocols {version} TLSv1.2 TLSv1.3; {level} {theirs}
            proxy_ssl_protocols {version}; proxy_http_version 1.1; proxy_set_header Connection '';
            upstream kept {{ server 127.0.0.1:{behind}; keepalive 4; }}
            upstream new {{ server 127.0.0.1:{behind}; }}
            server {{ listen 127.0.0.1:{behind} ssl; ssl_certificate one.pem; ssl_certificate_key one.key; ssl_session_cache shared:s:1m;
            return 200 '$ssl_protocol $connection_requests $ssl_session_reused'; }}
            server {{ listen 127.0.0.1:{port}; client_body_temp_path b; proxy_temp_path p;
            proxy_ssl_name one.test; proxy_ssl_trusted_certificate one.pem;
            location /open/ {{ proxy_pass https://$arg_to; }}
            location /plain/ {{ proxy_ssl_certificate one.pem; proxy_ssl_certificate_key one.key;
            proxy_pass https://$arg_to; }}
            location /own/ {{ proxy_ssl_certificate $arg_own.pem;
            proxy_ssl_certificate_key $arg_own.key; proxy_pass https://$arg_to; }}
            location /right/ {{ proxy_ssl_verify on; proxy_pass https://$arg_to; }}
            location /name/ {{ proxy_ssl_verify on; proxy_ssl_name two.test; proxy_pass https://$arg_to; }}
            location /unknown/ {{ proxy_ssl_verify on; proxy_ssl_trusted_certificate two.pem;
            proxy_pass https://$arg_to; }} }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
        // The files are beside the configuration, wherever that is from here.
        let check = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .args(["-t", "-q", "-c", "nginx.conf", "-p"])
            .arg(folder.file_name().unwrap())
            .current_dir(folder.parent().unwrap())
            .status();
        assert!(check.unwrap().success());
        let server = Server::new(&folder);
        wait_for("the start", || {
            TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
        let is = |path: &str, want: &str| {
            let answer = ask_for(port, path, "").unwrap();
            let is_so = match want {
                "502" => answer.starts_with("HTTP/1.1 502 "),
                _ => answer.ends_with(&format!("\r\n\r\n{version} {want}")),
            };
            assert!(is_so, "{version} {path}: {want}: {answer}");
        };
        is("/open/?to=kept", "1 .");
        is("/open/?to=kept", "2 .");
        is("/open/?to=new", "1 .");
        is("/open/?to=new", "1 r");
        for to in ["kept", "new"] {
            for place in ["name", "unknown", "name", "unknown"] {
                is(&format!("/{place}/?to={to}"), "502");
            }
        }
        is("/right/?to=kept", "1 .");
        is("/right/?to=kept", "2 .");
        is("/right/?to=new", "1 .");
        is("/right/?to=new", "1 r");
        is("/open/?to=kept", "3 .");
        for name in ["one", "two"] {
            copy(name, "own");
            is("/own/?to=new&own=own", "1 .");
            is("/own/?to=new&own=own", "1 r");
        }
        drop(server);
    }
    fs::remove_dir_all(folder).unwrap();
}

/// What a client hears besides the answer: whether the server asks for its certificate, and the
/// sessions that it may come back with.
#[derive(Default)]
struct Heard(Mutex<(bool, Vec<Session>)>);
impl Watch for Heard {
    fn session(&self, session: Session) {
        self.0.lock().unwrap().1.push(session);
    }
    fn piece(&self, out: bool, _: Version, piece: Piece, data: &[u8]) {
        if !out && piece == Piece::Message && data.first() == Some(&13) {
            self.0.lock().unwrap().0 = true;
        }
    }
}
/// How a client of the table below asks. The name of the handshake is not that of the request.
struct Caller<'a> {
    port: u16,
    newest: Version,
    is_h2: bool,
    identity: Option<&'a Identity>,
}
impl Caller<'_> {
    /// Whether the server wanted a certificate, its answer, and a session if there is one.
    fn ask(
        &self,
        name: &str,
        host: &str,
        session: Option<&Session>,
    ) -> (bool, String, Option<Session>) {
        let heard = Arc::new(Heard::default());
        let watch: Arc<dyn Watch> = heard.clone();
        let protocol: &[u8] = if self.is_h2 { b"h2" } else { b"http/1.1" };
        let settings = Settings {
            trust: Trust::Anyone,
            protocols: &[protocol],
            identity: self.identity,
            newest: self.newest,
            // The quick one, and that of the key of the server.
            groups: &[29, 23],
            session,
            watch: Some(&watch),
            ..Settings::default()
        };
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut client = Client::connect(stream, name.as_bytes(), &settings).unwrap();
        assert_eq!(client.protocol(), Some(protocol));
        let mut answer = Vec::new();
        if self.is_h2 {
            let mut input = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".to_vec();
            // GET / for the host.
            input.extend([0, 0, 5 + host.len() as u8, 1, 5, 0, 0, 0, 1]);
            input.extend([0x82, 0x87, 0x84, 0x41, host.len() as u8]);
            input.extend(host.as_bytes());
            client.write_all(&input).unwrap();
            client.flush().unwrap();
            let mut head = [0; 9];
            // The data of the stream, up to its end.
            while head[4] & 1 == 0 || head[8] != 1 {
                client.read_exact(&mut head).unwrap();
                let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
                client.read_exact(&mut body).unwrap();
                if head[3] == 0 {
                    answer.extend(body);
                }
            }
        } else {
            write!(
                client,
                "GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            client.flush().unwrap();
            client.read_to_end(&mut answer).unwrap();
        }
        client.keep();
        let (is_asked, sessions) = std::mem::take(&mut *heard.0.lock().unwrap());
        (
            is_asked,
            String::from_utf8(answer).unwrap(),
            sessions.into_iter().next(),
        )
    }
}

/// Whose certificates count is what the server says that the handshake names, whatever the server
/// for unknown names says, and whoever has the certificate of the address. A request for another
/// server gets in only where neither asks for one, and a session goes on only where it began.
#[test]
fn each_server_asks_for_certificates_of_its_own_clients() {
    #[derive(Clone, Copy, PartialEq)]
    struct Terms {
        demand: &'static str,
        authority: &'static str,
    }
    impl Terms {
        fn asks(self) -> bool {
            matches!(self.demand, "optional" | "on")
        }
        fn text(self) -> String {
            let Self { demand, authority } = self;
            match demand {
                // What is not there is off.
                "none" => format!("ssl_client_certificate {authority}.pem;"),
                _ => format!("ssl_client_certificate {authority}.pem; ssl_verify_client {demand};"),
            }
        }
    }
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-clients-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let input = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");
    for name in ["one.pem", "one.key", "two.pem", "authority.pem"] {
        fs::copy(Path::new(input).join(name), folder.join(name)).unwrap();
    }
    let identity = |name: &str| {
        let [chain, key] = ["pem", "key"].map(|kind| fs::read(format!("{input}/{name}.{kind}")));
        Identity::read(&chain.unwrap(), &key.unwrap()).unwrap()
    };
    // The second one is its own authority.
    let clients = [("authority", identity("anna")), ("two", identity("two"))];
    let own = "ssl_certificate one.pem; ssl_certificate_key one.key;";
    let answer = "return 200 '$server_name $ssl_client_verify $ssl_session_reused';";
    let mut servers = Vec::new();
    for demand in ["none", "off", "optional", "on"] {
        for authority in ["authority", "two"] {
            for has_own in [true, false] {
                let terms = Terms { demand, authority };
                if authority == "two" && !terms.asks() {
                    continue;
                }
                servers.push((
                    format!("{demand}-{authority}-{has_own}.test"),
                    terms,
                    has_own,
                ));
            }
        }
    }
    let defaults = ["off", "optional", "on"].map(|demand| Terms {
        demand,
        authority: "authority",
    });
    let ports: [u16; 3] = ports();
    let mut text = "daemon off; pid pid; error_log error.log; worker_processes 3; events {} http {
        access_log off; client_body_temp_path b; http2 on; ssl_session_cache shared:s:4m;"
        .to_owned();
    for (port, first) in ports.iter().zip(defaults) {
        let listen = format!("server {{ listen 127.0.0.1:{port} ssl; {answer} server_name");
        text += &format!("{listen} first.test; {own} {} }}", first.text());
        for (name, terms, has_own) in &servers {
            let own = if *has_own { own } else { "" };
            text += &format!("{listen} {name} also-{name}; {own} {} }}", terms.text());
        }
    }
    fs::write(folder.join("nginx.conf"), text + "}").unwrap();
    let server = Server::new(&folder);
    for port in ports {
        wait_for("the start", || {
            TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
    }
    // What comes of a handshake with FIRST and a request to ASKED, a server with this name.
    let want = |first: Terms, asked: Terms, is_same: bool, client: Option<&str>, name: &str| {
        let verdict = match client.filter(|_| first.asks()) {
            None => "NONE",
            Some(authority) if authority == first.authority => "SUCCESS",
            Some(_) => "FAILED",
        };
        match (asked.demand, verdict) {
            _ if !is_same && (first.asks() || asked.asks()) => "421 Misdirected Request".into(),
            ("on", "NONE") => "400 No required SSL certificate was sent".into(),
            (_, "FAILED") => "400 The SSL certificate error".into(),
            _ => format!("{name} {verdict}"),
        }
    };
    let rows = |port, default: Terms| {
        for (name, terms, _) in &servers {
            for client in [None, Some(&clients[0]), Some(&clients[1])] {
                for (newest, is_h2) in [
                    (Version::Tls12, false),
                    (Version::Tls12, true),
                    (Version::Tls13, false),
                    (Version::Tls13, true),
                ] {
                    let caller = Caller {
                        port,
                        newest,
                        is_h2,
                        identity: client.map(|(_, own)| own),
                    };
                    let client = client.map(|(authority, _)| *authority);
                    let row = format!(
                        "{}, {name}, {client:?}, {newest:?}, {is_h2}",
                        default.demand
                    );
                    // First of all, and once more with the session. One that did not get in may
                    // have a number in TLS 1.2, which nobody keeps.
                    let (is_asked, answer, session) = caller.ask(name, name, None);
                    let own = want(*terms, *terms, true, client, name);
                    assert_eq!(is_asked, terms.asks(), "{row}");
                    assert!(answer.contains(&own), "{row}: {answer}");
                    let is_in = own.starts_with(name.as_str());
                    assert!(!is_in || answer.ends_with(" ."), "{row}: {answer}");
                    if !is_in {
                        assert!(session.is_none() || newest == Version::Tls12, "{row}");
                        let (is_asked, answer, _) = caller.ask(name, name, session.as_ref());
                        assert!(is_asked && answer.contains(&own), "{row}: {answer}");
                    } else {
                        let session = &session.expect("a session");
                        let (is_asked, answer, _) = caller.ask(name, name, Some(session));
                        assert!(
                            !is_asked && answer.ends_with(&format!("{own} r")),
                            "{row}: {answer}"
                        );
                        // Its other name is that of the same server, which is not so for others.
                        let also = format!("also-{name}");
                        let (_, answer, _) = caller.ask(&also, name, Some(session));
                        assert!(answer.ends_with(&format!("{own} r")), "{row}: {answer}");
                        let (is_asked, answer, _) =
                            caller.ask("first.test", "first.test", Some(session));
                        let first = want(default, default, true, client, "first.test");
                        assert_eq!(is_asked, default.asks(), "{row}");
                        assert!(
                            answer.contains(&first) && !answer.ends_with(" r"),
                            "{row}: {answer}"
                        );
                    }
                    // One server in the handshake, and another one in the request. A name that
                    // nobody has stands for the first server.
                    for (shown, asked) in [
                        (name.as_str(), "first.test"),
                        ("first.test", name),
                        ("no.test", name),
                    ] {
                        let terms =
                            [shown, asked].map(|one| if one == name { *terms } else { default });
                        let (is_asked, answer, _) = caller.ask(shown, asked, None);
                        let want = want(terms[0], terms[1], false, client, asked);
                        assert_eq!(is_asked, terms[0].asks(), "{row}, {shown}");
                        assert!(answer.contains(&want), "{row}, {shown}: {answer}");
                    }
                }
            }
        }
    };
    std::thread::scope(|threads| {
        for (port, default) in ports.into_iter().zip(defaults) {
            threads.spawn(move || rows(port, default));
        }
    });
    drop(server);
    // Without a certificate at the first server there is none to borrow.
    let [port] = self::ports();
    let text = format!(
        "events {{}} http {{ server {{ listen 127.0.0.1:{port} ssl; }}
        server {{ listen 127.0.0.1:{port} ssl; server_name own.test; {own} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let check = Command::new(env!("CARGO_BIN_EXE_teapot"))
        .args(["-t", "-c", "nginx.conf", "-p"])
        .arg(&folder)
        .output()
        .unwrap();
    let text = String::from_utf8(check.stderr).unwrap();
    assert!(
        !check.status.success() && text.contains("no \"ssl_certificate\" is defined"),
        "{text}"
    );
    fs::remove_dir_all(folder).unwrap();
}

/// What a responder says of the certificate of the server goes to the clients behind the first one,
/// and what it says of a client's own decides about that client, while others go on. The responder
/// is in the path of its URL.
#[test]
fn a_responder_says_what_certificates_are_worth() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-status-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let text = fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../crates/bu-tls/tests/data/asked.pem"
    ));
    let text = text.unwrap();
    fs::write(folder.join("own.pem"), &text).unwrap();
    let answers: Vec<Vec<u8>> = bu_cipher::pem::texts(&text)
        .into_iter()
        .filter(|(label, _)| *label == b"OCSP RESPONSE")
        .map(|(_, body)| bu_cipher::pem::decode(body).unwrap())
        .collect();
    let responder = pausing(move |head| {
        let head = head.strip_prefix("GET /").unwrap();
        let (name, question) = head.split_once('/').unwrap();
        // DER in base64 begins like this, and a field of HTTP/1.1 is not needed.
        assert!(question.starts_with("ME") && question.contains(" HTTP/1.0\r\n"));
        let (pause, answer) = match name {
            "good" => (0, &answers[0]),
            "revoked" => (0, &answers[2]),
            "late" => (1, &answers[0]),
            _ => return (Duration::ZERO, b"HTTP/1.0 500 Away\r\n\r\n".to_vec()),
        };
        let mut out =
            b"HTTP/1.0 200 OK\r\nContent-Type: application/ocsp-response\r\n\r\n".to_vec();
        out.extend(answer);
        (Duration::from_secs(pause), out)
    });
    let [port] = ports();
    let mut text = "daemon off; pid pid; error_log error.log; events {} http { access_log off;
        client_body_temp_path b; ssl_certificate own.pem; ssl_certificate_key own.pem;
        ssl_client_certificate own.pem; http2 on; ssl_stapling_verify on;"
        .to_owned();
    for name in ["good", "revoked", "late", "away"] {
        let url = format!("http://127.0.0.1:{responder}/{name}");
        text += &format!(
            "server {{ listen 127.0.0.1:{port} ssl; server_name {name}.test; ssl_stapling on;
            ssl_stapling_responder {url}; ssl_verify_client optional; ssl_ocsp leaf;
            ssl_ocsp_responder {url}; return 200 $ssl_client_verify; }}"
        );
    }
    fs::write(folder.join("nginx.conf"), text + "}").unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let own = fs::read(folder.join("own.pem")).unwrap();
    let own = Identity::read(&own, &own).unwrap();
    let staple = |name: &str| {
        let settings = Settings {
            trust: Trust::Anyone,
            groups: &[29, 23],
            status: true,
            ..Settings::default()
        };
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let client = Client::connect(stream, name.as_bytes(), &settings).unwrap();
        client.status().unwrap()
    };
    assert_eq!(staple("good.test"), Status::Missing);
    wait_for("a staple", || staple("good.test") == Status::Good);
    // One that says that the server is no good helps nobody.
    for name in ["revoked.test", "away.test"] {
        assert_eq!(staple(name), Status::Missing);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(staple(name), Status::Missing);
    }
    let ask = |name: &str, is_h2, newest, identity| {
        let caller = Caller {
            port,
            newest,
            is_h2,
            identity,
        };
        caller.ask(name, name, None).1
    };
    for newest in [Version::Tls12, Version::Tls13] {
        for is_h2 in [false, true] {
            assert!(ask("good.test", is_h2, newest, Some(&own)).ends_with("SUCCESS"));
            for name in ["revoked.test", "away.test"] {
                let answer = ask(name, is_h2, newest, Some(&own));
                assert!(answer.contains("400 The SSL certificate error"), "{answer}");
                assert!(ask(name, is_h2, newest, None).ends_with("NONE"));
            }
        }
    }
    std::thread::scope(|threads| {
        let begun = Instant::now();
        let late = threads.spawn(|| ask("late.test", false, Version::Tls13, Some(&own)));
        while !late.is_finished() && begun.elapsed() < Duration::from_millis(500) {
            let begun = Instant::now();
            assert!(ask("late.test", false, Version::Tls13, None).ends_with("NONE"));
            assert!(begun.elapsed() < Duration::from_millis(500));
        }
        assert!(late.join().unwrap().ends_with("SUCCESS"));
        assert!(begun.elapsed() >= Duration::from_secs(1));
    });
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The files of a certificate can come from the name that a client says, which then leads to no
/// other folder, or from a part of that name. And a key that is in the configuration itself is in no
/// message, wherever it comes from there.
#[test]
fn certificates_have_the_names_of_clients() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-named-{}", std::process::id()));
    fs::create_dir_all(folder.join("sites")).unwrap();
    let own = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../crates/bu-tls/tests/data/asked.pem"
    );
    let own = fs::read_to_string(own).unwrap();
    fs::write(folder.join("sites/one.test"), &own).unwrap();
    fs::write(folder.join("outside"), &own).unwrap();
    let [port] = ports();
    let secret = own.split_once("-----BEGIN PRIVATE KEY-----").unwrap().1;
    let secret = secret.trim().lines().next().unwrap();
    let start = |certificate: &str, key: &str| {
        let text = format!(
            "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
            client_body_temp_path b; map $ssl_server_name $own {{ one.test \"data:{own}\";
            bare.test \"{own}\"; }}
            server {{ listen 127.0.0.1:{port} ssl; server_name ~^(?<first>.+)[.](?<last>.+)$;
            ssl_certificate \"{certificate}\"; ssl_certificate_key \"{key}\"; }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
        Server::new(&folder)
    };
    let reach = |name: &str| {
        let settings = Settings {
            trust: Trust::Anyone,
            groups: &[29, 23],
            ..Settings::default()
        };
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        Client::connect(stream, name.as_bytes(), &settings).is_ok()
    };
    let name = "sites/$ssl_server_name";
    let server = start(name, name);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    for (name, want) in [
        ("one.test", true),
        ("two.test", false),
        ("../outside", false),
        ("..", false),
    ] {
        assert_eq!(reach(name), want, "{name}");
    }
    let log = || fs::read_to_string(folder.join("error.log")).unwrap();
    let want = "sites/two.test\": open() failed (2: No such file or directory)";
    assert!(log().contains(want), "{}", log());
    drop(server);

    let certificate = format!("data:{own}");
    let server = start(&certificate, "data:$ssl_server_name secret");
    wait_for("the second start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(!reach("one.test"));
    let log = log();
    let want = "cannot load certificate key \"data:...\"";
    assert!(log.contains(want) && !log.contains("secret"), "{log}");
    drop(server);

    // All of it from a variable, and one where the word that says so is missing, or in the middle.
    let server = start("$own", "$own");
    wait_for("the third start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(reach("one.test") && !reach("bare.test"));
    drop(server);
    let server = start(&certificate, "sites/$own");
    wait_for("the fourth start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(!reach("one.test") && !reach("bare.test"));
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    let want = "sites/data:...\": open() failed";
    assert!(log.contains(want) && !log.contains(secret), "{log}");
    drop(server);

    // The names of groups, and a folder of the configuration that is relative itself.
    let _ = start("sites/$first.$last", "$last/../sites/$first.$last");
    fs::create_dir_all(folder.join("test")).unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
        .args(["-p", "./", "-c"])
        .arg(
            Path::new("..")
                .join(folder.file_name().unwrap())
                .join("nginx.conf"),
        )
        .current_dir(&folder)
        .stdin(Stdio::null())
        .spawn();
    let server = Server(server.unwrap());
    wait_for("the fifth start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(reach("one.test") && reach("ONE.test") && !reach("two.test"));
    drop(server);
    fs::remove_dir_all(&folder).unwrap();
}

/// What a request with early data can tell of it, and that a server without a word of it, one that
/// waits for the rest of the request, and one whose limits are others now have none. The server
/// without it has the certificate of the other one, and gets none by way of that one either.
#[test]
fn requests_ahead_of_the_handshake() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-early-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let own = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../crates/bu-tls/tests/data/asked.pem"
    );
    let [port] = ports();
    let write = |more: &str| {
        let text = format!(
            "daemon off; worker_processes 2; pid pid; error_log error.log; events {{}}
            http {{ access_log off; client_body_temp_path b; http2 on; {more}
            server {{ listen 127.0.0.1:{port} ssl; server_name on.test; ssl_early_data on;
            ssl_certificate {own}; ssl_certificate_key {own};
            location / {{ return 200 \"early [$ssl_early_data]\"; }}
            location /not {{ if ($ssl_early_data) {{ return 425; }} return 200 late; }} }}
            server {{ listen 127.0.0.1:{port} ssl; server_name off.test; }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
    };
    write("");
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let ask =
        |name: &str, request: &[u8], ahead: usize, protocol: &[u8], session: Option<&Session>| {
            let heard = Arc::new(Heard::default());
            let watch: Arc<dyn Watch> = heard.clone();
            let settings = Settings {
                trust: Trust::Anyone,
                protocols: &[protocol],
                groups: &[29, 23],
                session,
                early: Some(&request[..ahead]),
                watch: Some(&watch),
                ..Settings::default()
            };
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let wait = Some(Duration::from_secs(10));
            stream.set_read_timeout(wait).unwrap();
            let mut client = Client::connect(stream, name.as_bytes(), &settings).unwrap();
            let count = client.early();
            client.write_all(&request[count..]).unwrap();
            client.flush().unwrap();
            let mut answer = Vec::new();
            while !answer.ends_with(b"]") && !answer.ends_with(b"late") {
                let mut byte = [0];
                if client.read(&mut byte).unwrap() == 0 {
                    break;
                }
                answer.push(byte[0]);
            }
            client.keep();
            let session = std::mem::take(&mut *heard.0.lock().unwrap()).1.pop();
            let answer = String::from_utf8_lossy(&answer).into_owned();
            (count, answer, session)
        };
    let get = |path: &str| {
        format!("GET {path} HTTP/1.1\r\nHost: on.test\r\nConnection: close\r\n\r\n").into_bytes()
    };
    let mut two = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".to_vec();
    two.extend(b"\0\0\x0c\x01\x05\0\0\0\x01\x82\x87\x84\x41\x07on.test");
    let one = get("/");
    for (request, protocol) in [(&one, &b"http/1.1"[..]), (&two, b"h2")] {
        let whole = request.len();
        let (count, answer, session) = ask("on.test", request, whole, protocol, None);
        assert!(count == 0 && answer.ends_with("early []"), "{answer}");
        for (ahead, end) in [(whole, "early [1]"), (whole - 3, "early []")] {
            let (count, answer, _) = ask("on.test", request, ahead, protocol, session.as_ref());
            assert!(count == ahead && answer.ends_with(end), "{answer}");
        }
    }
    let first = || ask("on.test", &one, 0, b"http/1.1", None).2.unwrap();
    let other = b"GET / HTTP/1.1\r\nHost: off.test\r\n\r\n";
    let request = get("/not");
    let session = first();
    let ahead =
        |session: Option<&Session>| ask("on.test", &request, request.len(), b"http/1.1", session);
    let (count, answer, _) = ahead(Some(&session));
    assert!(count > 0 && answer.starts_with("HTTP/1.1 425"), "{answer}");
    let (count, answer, session) = ask("off.test", &one, one.len(), b"http/1.1", None);
    assert!(count == 0 && answer.ends_with("early []"), "{answer}");
    assert_eq!(session.unwrap().early(), 0);

    let session = first();
    let (count, answer, _) = ask("on.test", other, other.len(), b"http/1.1", Some(&session));
    assert!(count > 0 && answer.starts_with("HTTP/1.1 425"), "{answer}");

    let session = first();
    write("large_client_header_buffers 4 4k;");
    server.reload();
    wait_for("the reload", || ahead(Some(&session)).0 == 0);
    let (_, answer, _) = ahead(Some(&session));
    assert!(answer.ends_with("late"), "{answer}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// Two ranges of the same bytes come from one read of a thread, and an answer goes on where there is
/// no room for as much as postpone_output waits for. A part of an answer in another character set
/// stays in that.
#[test]
fn bodies_that_come_in_parts() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-parts-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; root .;
        client_body_temp_path b; proxy_temp_path p; charset_map koi8-r utf-8 {{ C1 D0B0; }}
        server {{ listen 127.0.0.1:{port}; default_type 'text/html; charset=koi8-r';
        location /text {{ aio threads; }}
        location /large/ {{ postpone_output 128k; proxy_pass http://127.0.0.1:{port}/; }}
        location /part/ {{ charset utf-8; override_charset on; proxy_set_header Range $http_range;
        proxy_pass http://127.0.0.1:{port}/; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let body: String = (0..30_000).map(|at| format!("{at:010}")).collect();
    fs::write(folder.join("text"), &body).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let answer = ask_for(port, "/text", "Range: bytes=0-99,0-99,50-149\r\n").unwrap();
    let parts: Vec<&str> = answer.split("/300000\r\n\r\n").skip(1).collect();
    assert_eq!(parts.len(), 3, "{answer}");
    for (part, want) in parts.iter().zip([0..100, 0..100, 50..150]) {
        assert!(part.starts_with(&body[want]), "{answer}");
    }
    let answer = ask_for(port, "/large/text", "").unwrap();
    assert!(answer.ends_with(&format!("\r\n\r\n{body}")));
    for (field, name) in [("", "utf-8"), ("Range: bytes=0-9\r\n", "koi8-r")] {
        let answer = ask_for(port, "/part/text", field).unwrap();
        assert!(answer.contains(&format!("text/html; charset={name}\r\n")));
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The end of TLS can come right behind an answer, and long before that of the connection, which
/// then is no good for a request that goes out only once.
#[test]
fn a_server_that_ends_tls_behind_its_answer_gets_no_other_request_there() {
    struct One(Rc<Site>);
    impl Sites for One {
        fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
            Some(Rc::clone(&self.0))
        }
    }
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-ended-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = behind.local_addr().unwrap();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; proxy_http_version 1.1;
        proxy_set_header Connection ''; upstream kept {{ server {to}; keepalive 4; }}
        server {{ listen 127.0.0.1:{port}; location / {{ proxy_pass https://kept; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let connect = || TcpStream::connect(("127.0.0.1", port));
    wait_for("the start", || connect().is_ok());
    let certificate = include_bytes!("../../batteries/web-server/input/one.pem");
    let key = include_bytes!("../../batteries/web-server/input/one.key");
    let own = Rc::new(Identity::read(certificate, key).unwrap());
    let site = One(Rc::new(Site::new(vec![(own, None)])));
    let limit = Some(Duration::from_secs(10));
    let mut open = Vec::new();
    behind.set_nonblocking(true).unwrap();
    for _ in 0..2 {
        let mut client = connect().unwrap();
        client.set_read_timeout(limit).unwrap();
        write!(client, "POST / HTTP/1.0\r\nContent-Length: 1\r\n\r\nx").unwrap();
        let other = RefCell::new(None);
        wait_for("a connection of its own", || {
            *other.borrow_mut() = behind.accept().ok();
            other.borrow().is_some()
        });
        let (mut other, _) = other.into_inner().unwrap();
        other.set_nonblocking(false).unwrap();
        other.set_read_timeout(limit).unwrap();
        let (mut tls, mut room) = (server::Server::default(), [0; 4096]);
        while !tls.plain.ends_with(b"\r\n\r\nx") {
            let count = other.read(&mut room).unwrap();
            assert!(count > 0);
            tls.take(&room[..count], &site).unwrap();
            other.write_all(&tls.out).unwrap();
            tls.out.clear();
        }
        // A long record is read along with what follows it.
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: 9000\r\n\r\n{:9000}", "");
        tls.send(answer.as_bytes(), answer.len()).unwrap();
        tls.close();
        other.write_all(&tls.out).unwrap();
        open.push(other);
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_name_that_nobody_answers_holds_up_no_other_client() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-names-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let names = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ([port], names_at) = (ports(), names.local_addr().unwrap());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        resolver {names_at} ipv6=off; resolver_timeout 2s;
        client_body_temp_path bodies; proxy_temp_path answers;
        server {{ listen 127.0.0.1:{port}; location = /page {{ return 200 page; }}
        location / {{ proxy_pass http://$arg_name:{port}/page; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
    let heard = std::sync::Arc::clone(&asked);
    // It knows good.test alone, and says nothing of any other name. The thread ends with the test.
    std::thread::spawn(move || {
        let mut message = [0; 512];
        while let Ok((size, client)) = names.recv_from(&mut message) {
            let question = &message[12..size];
            let is_good = question.starts_with(b"\x04good\x04test\0");
            heard.lock().unwrap().push(is_good);
            if is_good {
                let head = [&message[..2], &[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]].concat();
                let record = [0xc0, 12, 0, 1, 0, 1, 0, 0, 1, 0, 0, 4, 127, 0, 0, 1];
                // Behind the name are the type and the class: 4 bytes.
                let answer = [&head, &question[..15], &record[..]].concat();
                names.send_to(&answer, client).unwrap();
            }
        }
    });
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/page", "").is_some());
    let begun = Instant::now();
    let mut first = TcpStream::connect(("127.0.0.1", port)).unwrap();
    first
        .write_all(b"GET /?name=lost.test HTTP/1.0\r\n\r\n")
        .unwrap();
    wait_for("the question", || !asked.lock().unwrap().is_empty());
    for _ in 0..3 {
        let answer = ask_for(port, "/?name=good.test", "").unwrap();
        assert!(answer.ends_with("page"), "{answer}");
    }
    assert!(begun.elapsed() < Duration::from_secs(2));
    // The answer is kept, so there is one question.
    let is_good = |is_good: &&bool| **is_good;
    assert_eq!(asked.lock().unwrap().iter().filter(is_good).count(), 1);
    let mut answer = String::new();
    first.read_to_string(&mut answer).unwrap();
    assert!(answer.contains(" 502 "), "{answer}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A name server that no question can go to makes way at once. A name with the end of a line in it
/// reaches no server, though this one knows any name. And a part of a page stays as it is, since
/// its head says which bytes it has.
#[test]
fn a_server_behind_a_name_gets_its_own_requests() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-any-name-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let names = UdpSocket::bind("127.0.0.1:0").unwrap();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let ([port], names_at) = (ports(), names.local_addr().unwrap());
    let to = behind.local_addr().unwrap().port();
    // Nobody may send to the first address without a word to the system.
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        resolver 255.255.255.255 {names_at} ipv6=off valid=1ms; resolver_timeout 3s;
        client_body_temp_path bodies; proxy_temp_path answers; sub_filter one three;
        server {{ listen 127.0.0.1:{port}; location = /page {{ return 200 page; }}
        location = /part {{ error_page 404 =200 /to/a/; return 404; }}
        location ~ ^/to/([^/]+)/ {{ proxy_pass http://$1.test:{to}/; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    // Both threads end with the test.
    std::thread::spawn(move || {
        let mut message = [0; 512];
        while let Ok((size, client)) = names.recv_from(&mut message) {
            let head = [&message[..2], &[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]].concat();
            let record = [0xc0, 12, 0, 1, 0, 1, 0, 0, 1, 0, 0, 4, 127, 0, 0, 1];
            let answer = [&head, &message[12..size], &record[..]].concat();
            names.send_to(&answer, client).unwrap();
        }
    });
    let heads = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&heads);
    std::thread::spawn(move || {
        for client in behind.incoming() {
            let (mut client, mut head) = (client.unwrap(), Vec::new());
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && client.read(&mut byte).unwrap() > 0 {
                head.push(byte[0]);
            }
            seen.lock().unwrap().push(String::from_utf8(head).unwrap());
            let answer = "HTTP/1.1 206 Partial Content\r\nContent-Type: text/html\r\n\
                Content-Length: 3\r\nContent-Range: bytes 5-7/9\r\n\r\none";
            client.write_all(answer.as_bytes()).unwrap();
        }
    });
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/page", "").is_some());
    // The servers take turns, so one of the two begins with the first one.
    for name in ["a", "b"] {
        let answer = ask_for(port, &format!("/to/{name}/"), "").unwrap();
        assert!(answer.contains(" 206 "), "{answer}");
        assert!(answer.contains("\r\nContent-Length: 3\r\n"), "{answer}");
        assert!(
            answer.contains("\r\nContent-Range: bytes 5-7/9\r\n"),
            "{answer}"
        );
        assert!(answer.ends_with("\r\n\r\none"), "{answer}");
    }
    for name in ["a%0d%0ab", "a%0d%0a%0d%0ab", "a%20b", "a%09b"] {
        let answer = ask_for(port, &format!("/to/{name}/"), "").unwrap();
        assert!(answer.contains(" 502 "), "{answer}");
    }
    let hosts = ["a", "b"].map(|name| format!("\r\nHost: {name}.test:{to}\r\n"));
    let heads = heads.lock().unwrap();
    assert_eq!(heads.len(), 2, "{heads:?}");
    assert!(
        heads
            .iter()
            .zip(&hosts)
            .all(|(head, host)| head.contains(host)),
        "{heads:?}"
    );
    drop(heads);
    // With another code it still is a part, whose bytes the other server has counted.
    let answer = ask_for(port, "/part", "").unwrap();
    assert!(answer.contains(" 200 "), "{answer}");
    assert!(answer.ends_with("\r\n\r\none"), "{answer}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A server behind that answers with what a cache keeps, late or never where the path says so. The
/// body of an answer to /parts comes behind its head, and is another one each time.
fn behind() -> u16 {
    static COUNT: AtomicU8 = AtomicU8::new(0);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = |mut stream: TcpStream| {
        let (mut got, mut room) = (Vec::<u8>::new(), [0; 1 << 16]);
        while !got.windows(4).any(|part| part == b"\r\n\r\n") {
            match stream.read(&mut room) {
                Ok(count) if count > 0 => got.extend(&room[..count]),
                _ => return,
            }
        }
        let has = |path: &[u8]| got.windows(path.len()).any(|part| part == path);
        if has(b"/dies") {
            return;
        }
        if has(b"/slow") {
            std::thread::sleep(Duration::from_millis(700));
        }
        let head = "HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\n";
        if has(b"/endless") {
            let _ = write!(stream, "{head}\r\n");
            while stream.write_all(&room[..99]).is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
            return;
        }
        let head = format!("{head}Content-Length: 2\r\nConnection: close\r\n\r\n");
        if has(b"/parts") {
            let count = COUNT.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(300));
            let _ = stream.write_all(head.as_bytes());
            std::thread::sleep(Duration::from_millis(300));
            let _ = write!(stream, "{count:02}");
        } else {
            let _ = write!(stream, "{head}ok");
        }
        // A body that is still on its way would break the answer off.
        while matches!(stream.read(&mut room), Ok(1..)) {}
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

/// A request whose client left goes on for a cache, but not past the limits, and what it says of
/// itself still counts. And a body that is too large for a mirror ends there.
#[test]
fn what_a_client_leaves_behind() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-left-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), behind());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; client_max_body_size 9;
        proxy_cache_path cache keys_zone=all:1m; limit_conn_zone $server_port zone=clients:1m;
        add_header X-Kept $upstream_cache_status;
        server {{ listen 127.0.0.1:{port}; set $own $arg_own;
        location / {{ proxy_cache all; proxy_no_cache $own; proxy_pass http://127.0.0.1:{other}; }}
        location /slow/one {{ limit_conn clients 1; proxy_cache all; proxy_pass http://127.0.0.1:{other}; }}
        location /copied {{ mirror /slow; proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let get = |path: &str| ask_for(port, path, "").unwrap_or_default();
    wait_for("the start", || get("/start").contains(" 200 "));
    let leave = |path: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {path} HTTP/1.0\r\n\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
    };
    leave("/slow/one");
    assert!(get("/slow/one?more").contains(" 503 "));
    leave("/slow?own=1");
    leave("/slow?own=");
    std::thread::sleep(Duration::from_millis(1000));
    for (path, kept) in [
        ("/slow/one", "HIT"),
        ("/slow?own=1", "MISS"),
        ("/slow?own=", "HIT"),
    ] {
        let answer = get(path);
        assert!(answer.contains(&format!("X-Kept: {kept}")), "{answer}");
    }
    let chunked = "Transfer-Encoding: chunked\r\n\r\n5\r\n12345\r\n5\r\n12345\r\n";
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let limit = Some(Duration::from_secs(10));
    stream.set_read_timeout(limit).unwrap();
    write!(stream, "POST /copied HTTP/1.1\r\nHost: x\r\n{chunked}").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an end");
    assert!(answer.contains(" 413 "), "{answer}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A copy can take longer than its request, while others of the connection go on. And what comes
/// of a body before the server says yes is only a part of what a copy needs.
#[test]
fn copies_of_requests_over_http_2() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-copies-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), behind());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        client_body_temp_path bodies; proxy_temp_path answers;
        server {{ listen 127.0.0.1:{port};
        location / {{ proxy_pass http://127.0.0.1:{other}; }}
        location = /copy {{ mirror /slow; mirror_request_body off; proxy_pass http://127.0.0.1:{other}; }}
        location = /asks {{ auth_request /slow; mirror /fast; proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let connect = || TcpStream::connect(("127.0.0.1", port));
    wait_for("the start", || connect().is_ok());
    let mut stream = connect().unwrap();
    let limit = Some(Duration::from_secs(10));
    stream.set_read_timeout(limit).unwrap();
    let ask = |method: u8, path: &str, id: u8| {
        let mut head = vec![method, 0x86, 0x04, path.len() as u8];
        head.extend(path.bytes());
        head.extend(b"\x41\x01x");
        // A GET ends with its head.
        let flags = if method == 0x82 { 5 } else { 4 };
        [&[0, 0, head.len() as u8, 1, flags, 0, 0, 0, id], &head[..]].concat()
    };
    // Wait for a frame of a kind for a request.
    let next = |stream: &mut TcpStream, id: u8, kind: u8| loop {
        let mut head = [0; 9];
        stream.read_exact(&mut head).expect("a frame");
        let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
        stream.read_exact(&mut body).expect("a whole frame");
        if (head[3], head[8]) == (kind, id) {
            break;
        }
    };
    let start = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0";
    stream.write_all(start).unwrap();
    for (path, id) in [("/copy", 1), ("/a", 3), ("/b", 5)] {
        stream.write_all(&ask(0x82, path, id)).unwrap();
        next(&mut stream, id, 0);
    }
    // As much as there is room for at first, and more once that has gone to a file.
    let mut input = ask(0x83, "/asks", 7);
    for size in [1 << 14, 1 << 14, 1 << 14, (1 << 14) - 1] {
        input.extend(&u32::to_be_bytes(size)[1..]);
        input.extend(b"\0\0\0\0\0\x07");
        input.resize(input.len() + size as usize, b'x');
    }
    stream.write_all(&input).unwrap();
    next(&mut stream, 7, 8);
    stream.write_all(b"\0\0\x01\0\x01\0\0\0\x07x").unwrap();
    next(&mut stream, 7, 1);
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The next request of a connection waits neither for all of the answer to a copy, nor for an
/// update that begins after everything else. And a password is still asked for where the server
/// that has a say fails.
#[test]
fn what_goes_on_beside_a_request() {
    let _turn = TURN.lock();
    let never = TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = never.local_addr().unwrap().port();
    let folder = std::env::temp_dir().join(format!("teapot-beside-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), behind());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers;
        proxy_cache_path cache keys_zone=all:1m; limit_req_zone $server_port zone=turns:1m rate=2r/s;
        server {{ listen 127.0.0.1:{port};
        location / {{ proxy_pass http://127.0.0.1:{other}; }}
        location = /copy {{ mirror /endless; proxy_pass http://127.0.0.1:{other}; }}
        location = /spend {{ limit_req zone=turns burst=9; proxy_pass http://127.0.0.1:{other}; }}
        location = /delayed {{ mirror /old; proxy_pass http://127.0.0.1:{other}; }}
        location = /old {{ limit_req zone=turns burst=9; proxy_cache all; proxy_cache_valid 1s;
            proxy_ignore_headers Cache-Control; proxy_cache_use_stale updating;
            proxy_cache_background_update on; proxy_pass http://127.0.0.1:{other}; }}
        location = /asks {{ satisfy any; auth_basic own; auth_basic_user_file none;
            auth_request /dead; proxy_pass http://127.0.0.1:{other}; }}
        location = /dead {{ proxy_pass http://127.0.0.1:1; }}
        location = /nginx.conf {{ root .; mirror /never; mirror_request_body off; }}
        location = /never {{ proxy_read_timeout 500ms; proxy_pass http://127.0.0.1:{silent}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let get = |path: &str| ask_for(port, path, "").unwrap_or_default();
    wait_for("the start", || get("/start").contains(" 200 "));
    assert!(get("/old").ends_with("ok"));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let limit = Some(Duration::from_secs(10));
    stream.set_read_timeout(limit).unwrap();
    let mut next = |path: &str| {
        write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut got = Vec::new();
        while !got.ends_with(b"\r\n\r\nok") {
            let mut byte = [0];
            stream.read_exact(&mut byte).expect(path);
            got.extend(byte);
        }
    };
    next("/copy");
    next("/a");
    // The time of the answer is over, and the copy has to wait for its turn.
    std::thread::sleep(Duration::from_millis(2100));
    assert!(get("/spend").ends_with("ok"));
    next("/delayed");
    next("/b");
    let answer = get("/asks");
    assert!(answer.contains(" 500 "), "{answer}");
    let field = "WWW-Authenticate: Basic realm=\"own\"";
    assert!(answer.contains(field), "{answer}");
    // The time of a copy counts too while the rest of a body is awaited, for up to 5 seconds.
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = "POST /nginx.conf HTTP/1.1\r\nHost: x\r\nContent-Length: 9\r\n\r\n";
    write!(stream, "{head}part").unwrap();
    std::thread::sleep(Duration::from_millis(2000));
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    assert!(log.contains("upstream timed out"), "{log}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// News of a client can be there already when news of the other server makes the answer pause.
#[test]
fn a_pause_does_not_end_a_client_that_had_something_to_say() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-pause-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port] = ports();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = behind.local_addr().unwrap();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers;
        server {{ listen 127.0.0.1:{port}; limit_rate 20000; postpone_output 0;
        location = /pid {{ return 200 $pid; }} location / {{ proxy_pass http://{to}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/pid", "").is_some());
    let pid = ask_for(port, "/pid", "").unwrap();
    let pid = pid.rsplit("\r\n").next().unwrap();
    let signal = |name: &str| {
        let sent = Command::new("kill").args([name, pid]).status();
        assert!(sent.unwrap().success());
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let limit = Some(Duration::from_secs(10));
    client.set_read_timeout(limit).unwrap();
    let request = "GET / HTTP/1.1\r\nHost: x\r\n\r\n";
    client.write_all(request.as_bytes()).unwrap();
    let (mut other, _) = behind.accept().unwrap();
    other.read_exact(&mut [0; 9]).unwrap();
    write!(other, "HTTP/1.1 200 OK\r\nContent-Length: 30000\r\n\r\n").unwrap();
    client.read_exact(&mut [0; 9]).unwrap();
    // Both have news for the worker once it goes on, in this order.
    signal("-STOP");
    other.write_all(&[b'x'; 30000]).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    client.write_all(request.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    signal("-CONT");
    let (mut count, mut room) = (0, [0; 1 << 12]);
    while count < 30000 {
        let got = client.read(&mut room).unwrap();
        assert!(got > 0, "an end after {count} bytes");
        count += room[..got].iter().filter(|byte| **byte == b'x').count();
    }
    drop((client, other, server));
    fs::remove_dir_all(folder).unwrap();
}

/// An update whose page of an error is old too ends there, and what a cache said of one place is
/// not for the next. And a server that begins an answer to a copy is there again.
#[test]
fn copies_and_updates_where_servers_fail() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-fail-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other, spare) = (ports(), behind(), behind());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; proxy_cache_path cache keys_zone=all:1m;
        upstream gone {{ server 127.0.0.1:1 down; }}
        upstream here {{ server 127.0.0.1:{other}; }}
        upstream pair {{ server 127.0.0.1:{other} max_fails=1 fail_timeout=1s;
            server 127.0.0.1:{spare} max_fails=0 backup; }}
        add_header X-Server $upstream_addr; add_header X-Kept :$upstream_cache_status: always;
        proxy_cache_key $uri; proxy_cache_valid 1s; proxy_ignore_headers Cache-Control;
        server {{ listen 127.0.0.1:{port};
        location / {{ proxy_pass http://127.0.0.1:{other}; }}
        location /old/ {{ proxy_cache all; proxy_cache_use_stale updating;
            proxy_cache_background_update on; error_page 502 = /old/page; proxy_pass http://$http_to; }}
        location /kept/ {{ proxy_cache all; error_page 502 = /plain; proxy_pass http://$http_to; }}
        location /pair/ {{ proxy_pass http://pair; }}
        location = /copied {{ mirror /pair/endless; proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let get =
        |path: &str, to: &str| ask_for(port, path, &format!("To: {to}\r\n")).unwrap_or_default();
    wait_for("the start", || get("/start", "").contains(" 200 "));
    for path in ["/old/one", "/old/page", "/kept/one"] {
        assert!(get(path, "here").ends_with("ok"));
    }
    assert!(get("/pair/dies", "").contains(" 502 "));
    std::thread::sleep(Duration::from_millis(2100));
    assert!(get("/old/one", "gone").contains(":STALE:"));
    let answer = get("/kept/one", "gone");
    assert!(
        answer.contains(" 200 ") && answer.contains("::"),
        "{answer}"
    );
    assert!(get("/copied", "").ends_with("ok"));
    std::thread::sleep(Duration::from_millis(200));
    let answer = get("/pair/one", "");
    assert!(answer.contains(&format!(":{other}\r\n")), "{answer}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A request that goes on without its client counts at once, also for what came along with the
/// word that it is over. And an update gets all of its answer without the client.
#[test]
fn clients_of_http_2_that_leave() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-leave-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), behind());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        client_body_temp_path bodies; proxy_temp_path answers; proxy_cache_path cache keys_zone=all:1m;
        http2_max_concurrent_streams 1; proxy_cache all;
        server {{ listen 127.0.0.1:{port};
        location / {{ proxy_pass http://127.0.0.1:{other}; }}
        location = /parts {{ proxy_cache_valid 1s; proxy_ignore_headers Cache-Control;
            proxy_cache_use_stale updating; proxy_cache_background_update on;
            proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    let get = |path: &str| ask_for(port, path, "").unwrap_or_default();
    wait_for("the start", || get("/start").contains(" 200 "));
    let first = get("/parts");
    let connect = || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let limit = Some(Duration::from_secs(10));
        stream.set_read_timeout(limit).unwrap();
        let start = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0";
        stream.write_all(start).unwrap();
        stream
    };
    let ask = |method: &[u8], path: &str, id: u8| {
        let mut head = [method, b"\x86\x04", &[path.len() as u8]].concat();
        head.extend(path.bytes());
        head.extend(b"\x41\x01x");
        [&[0, 0, head.len() as u8, 1, 5, 0, 0, 0, id], &head[..]].concat()
    };
    // The kind and the first bytes of the next frame for a request.
    let next = |stream: &mut TcpStream| loop {
        let mut head = [0; 9];
        stream.read_exact(&mut head).expect("a frame");
        let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
        stream.read_exact(&mut body).expect("a whole frame");
        if head[8] != 0 {
            break (head[8], head[3], body);
        }
    };
    let mut stream = connect();
    stream.write_all(&ask(b"\x82", "/slow?1", 1)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let reset = b"\0\0\x04\x03\0\0\0\0\x01\0\0\0\x08";
    let input = [&reset[..], &ask(b"\x82", "/slow?2", 3)].concat();
    stream.write_all(&input).unwrap();
    // RST_STREAM with REFUSED_STREAM.
    assert_eq!(next(&mut stream), (3, 3, vec![0, 0, 0, 7]));
    std::thread::sleep(Duration::from_millis(1000));
    stream.write_all(&ask(b"\x82", "/slow?3", 5)).unwrap();
    assert_eq!(next(&mut stream).0, 5);
    std::thread::sleep(Duration::from_millis(1000));
    let mut stream = connect();
    stream
        .write_all(&ask(b"\x02\x04HEAD", "/parts", 1))
        .unwrap();
    assert_eq!(next(&mut stream).0, 1);
    drop(stream);
    std::thread::sleep(Duration::from_millis(1200));
    let body = |answer: &str| answer.rsplit("\r\n").next().unwrap().to_owned();
    assert_ne!(body(&get("/parts")), body(&first));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A value that needs itself is empty there, and neither ends the worker nor takes for ever. And a
/// 304 names no coding: a client whose body was unpacked would take it for a packed one. Nor has it
/// the tag of a page whose texts are changed.
#[test]
fn values_that_need_themselves_and_a_304_from_a_cache() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-round-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let [port, behind] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; proxy_cache_path cache keys_zone=z:1m; proxy_cache_valid 1m; gzip_http_version 1.0;
        split_clients $a $a {{ * a; }} geo $b $b {{ default b; }}
        map $c$d $c {{ volatile; default \"c$c$d\"; }} map $d$c $d {{ volatile; default \"d$d$c\"; }}
        server {{ listen 127.0.0.1:{behind}; return 200 text;
            add_header Content-Encoding gzip; add_header ETag 'W/\"x\"'; }}
        server {{ listen 127.0.0.1:{port}; root $request_filename;
            location = /all {{ return 200 \"$a $b $c $request_filename\"; }}
            location = /link {{ secure_link w; secure_link_md5 $secure_link; return 200 [$secure_link]; }}
            location /changed {{ proxy_pass http://127.0.0.1:{behind}; proxy_cache z;
                sub_filter text word; sub_filter_types *; }}
            location /kept {{ proxy_pass http://127.0.0.1:{behind}; proxy_cache z; gunzip on; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let all = ask_for(port, "/all", "").unwrap();
    assert!(all.contains("\r\n\r\na b cd "), "{all}");
    assert!(ask_for(port, "/link", "").unwrap().ends_with("[]"));
    let packed = "Accept-Encoding: gzip\r\n";
    let first = ask_for(port, "/kept", packed).unwrap();
    assert!(first.contains("Content-Encoding: gzip\r\n"), "{first}");
    for fields in ["", packed] {
        let fields = format!("If-None-Match: \"x\"\r\n{fields}");
        let answer = ask_for(port, "/kept", &fields).unwrap();
        assert!(answer.starts_with("HTTP/1.1 304 "), "{answer}");
        assert!(!answer.contains("Content-Encoding"), "{answer}");
        assert!(answer.contains("ETag: W/\"x\""), "{answer}");
    }
    ask_for(port, "/changed", packed).unwrap();
    let answer = ask_for(port, "/changed", "If-None-Match: \"x\"\r\n").unwrap();
    assert!(answer.starts_with("HTTP/1.1 304 "), "{answer}");
    assert!(!answer.contains("ETag"), "{answer}");
    // What the server sent is not in gzip, as it said.
    let answer = ask_for(port, "/kept/new", "").unwrap();
    assert!(!answer.ends_with("\ntext"), "{answer}");
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    assert!(
        log.contains("[error] ") && log.contains("cannot be unpacked"),
        "{log}"
    );
    assert!(!log.contains("[alert]"), "{log}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// Something in place of PHP: it takes requests in records, as many as come on one connection, and
/// says what it got. An answer to /cut ends in the middle of a record. One to /sized has its size,
/// a warning behind the head, and its end later; with /sized/cut that never comes. /leave says yes,
/// and takes its time. /endless has no body, and warns for ever.
fn application() -> u16 {
    fn record(out: &mut Vec<u8>, kind: u8, content: &[u8]) {
        let [high, low] = u16::try_from(content.len()).unwrap().to_be_bytes();
        out.extend([1, kind, 0, 1, high, low, 0, 0]);
        out.extend(content);
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = |mut stream: TcpStream| {
        for count in 1.. {
            // What came in the records of parameters, 4, and of the body, 5.
            let mut got = [Vec::new(), Vec::new()];
            loop {
                let mut header = [0; 8];
                if stream.read_exact(&mut header).is_err() {
                    return;
                }
                let size = u16::from_be_bytes([header[4], header[5]]);
                let mut content = vec![0; usize::from(size) + usize::from(header[6])];
                stream.read_exact(&mut content).unwrap();
                content.truncate(size.into());
                match header[1] {
                    kind @ (4 | 5) if size > 0 => got[usize::from(kind) - 4].extend(content),
                    5 => break,
                    _ => (),
                }
            }
            let mut out = Vec::new();
            let has = |path: &[u8]| got[0].windows(path.len()).any(|part| part == path);
            let is_cut = has(b"/cut");
            if has(b"/leave") {
                std::thread::sleep(Duration::from_millis(600));
                record(&mut out, 6, b"Status: 204 Yes\n\n");
                record(&mut out, 3, &[0; 8]);
                stream.write_all(&out).unwrap();
                continue;
            }
            if has(b"/endless") {
                record(&mut out, 6, b"Status: 204 No\n\n");
                while stream.write_all(&out).is_ok() {
                    out.clear();
                    record(&mut out, 7, b"a warning\n");
                    std::thread::sleep(Duration::from_millis(100));
                }
                return;
            }
            if has(b"/sized") || has(b"/bare") || has(b"/old") {
                let text = match () {
                    () if has(b"/bare") => "Status: 204 No\n\n".into(),
                    () if has(b"IF_NONE_MATCH") => "Status: 304 No\n\n".into(),
                    () if has(b"/old") => {
                        format!("Cache-Control: max-age=1\nETag: \"a\"\n\n{count}")
                    }
                    () => format!("Cache-Control: max-age=60\nContent-Length: 1\n\n{count}"),
                };
                record(&mut out, 6, text.as_bytes());
                record(&mut out, 7, b"a warning\n");
                stream.write_all(&out).unwrap();
                std::thread::sleep(Duration::from_millis(200));
                if is_cut {
                    return;
                }
                out.clear();
                record(&mut out, 3, &[0; 8]);
                stream.write_all(&out).unwrap();
                continue;
            }
            record(&mut out, 7, b"a warning\n");
            let sum: u64 = got[1].iter().map(|byte| u64::from(*byte)).sum();
            let size = got[1].len();
            let head = "Status: 201 Made\nCache-Control: max-age=60\n\n";
            let text = format!("{head}request {count}, body {size} {sum}, ");
            record(&mut out, 6, &[text.as_bytes(), &got[0]].concat());
            if is_cut {
                out.pop();
                let _ = stream.write_all(&out);
                return;
            }
            record(&mut out, 6, b"");
            record(&mut out, 3, &[0; 8]);
            stream.write_all(&out).unwrap();
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

/// A body that comes in chunks goes to an application with its size, which the original leaves
/// out, so that PHP takes it for an empty one. And a client names no proxy to it. An answer without
/// its end is not whole for the client, nor for a cache, where the original takes it for a good one.
#[test]
fn an_application_gets_requests_in_records() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-records-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], app) = (ports(), application());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        fastcgi_cache_path cache keys_zone=c:1m; fastcgi_temp_path temp;
        client_body_temp_path body; upstream app {{ server 127.0.0.1:{app}; keepalive 2; }}
        server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }}
        location / {{ fastcgi_pass app; fastcgi_keep_conn on; fastcgi_request_buffering off;
            fastcgi_param SCRIPT $fastcgi_script_name; fastcgi_param INFO $fastcgi_path_info;
            fastcgi_param SIZE $content_length;
            fastcgi_split_path_info ^(/[^/]*)(/.*)$; }}
        location /cut {{ fastcgi_pass app; fastcgi_param SCRIPT $uri; fastcgi_cache c;
            fastcgi_cache_key $uri; fastcgi_cache_valid any 1m;
            add_header X-Cache $upstream_cache_status always; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    for count in 1..3 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            stream,
            "POST /a/b HTTP/1.1\r\nHost: x\r\nConnection: close\r\nProxy: evil\r\nX-Two: 1\r\n\
             X-Two: 2\r\nTransfer-Encoding: chunked\r\n\r\n"
        )
        .unwrap();
        for part in [&[1; 70_000][..], &[2; 5]] {
            write!(stream, "{:x}\r\n", part.len()).unwrap();
            stream.write_all(part).unwrap();
            stream.write_all(b"\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        stream.write_all(b"0\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 201 Made\r\n"), "{answer}");
        // The second one has the connection of the first one.
        let text = format!(
            "request {count}, body 70005 70010, \x06\x02SCRIPT/a\x04\x02INFO/b\x04\x05SIZE70005"
        );
        assert!(answer.contains(&text), "{answer}");
        assert!(answer.contains("\x0a\x04HTTP_X_TWO1, 2") && !answer.contains("evil"));
        assert!(answer.ends_with("\r\n0\r\n\r\n"), "{answer}");
    }
    for _ in 0..2 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"GET /cut HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let is_right = answer.contains("X-Cache: MISS") && !answer.ends_with("0\r\n\r\n");
        assert!(is_right, "{answer}");
    }
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    assert!(
        log.contains("FastCGI sent in stderr: \"a warning\" while"),
        "{log}"
    );
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// Something in place of a gRPC server: it sends each part of a body back as it comes, and takes no
/// more than five bytes before it has done that. Its trailer names the connection. On /leave it
/// takes a second request of a connection for one too many, on /sized the head has the size of the
/// answer, and on /late and /never a body comes back only as its size: /late has room for it once ROOM has
/// news, and /never has none.
fn echo_in_frames(room: mpsc::Receiver<()>) -> u16 {
    use bu_http::h2::{self, hpack, Frame};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let room = Arc::new(Mutex::new(room));
    let answer = move |mut stream: TcpStream, number: usize| {
        let mut out = Vec::new();
        h2::frame(&mut out, h2::SETTINGS, 0, 0, b"\0\x04\0\0\0\x05");
        stream.write_all(&out).unwrap();
        stream.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
        let block = |fields: &[(&str, &str)]| {
            let mut out = Vec::new();
            for (name, value) in fields {
                hpack::encode(&mut out, name.as_bytes(), value.as_bytes());
            }
            out
        };
        let mut decoder = hpack::Decoder::default();
        // The size of a body that does not come back.
        let mut whole = None;
        while let Ok(frame) = Frame::read(&mut stream) {
            let (id, mut out) = (frame.stream, Vec::new());
            if frame.kind == h2::HEADERS {
                let fields = decoder.decode(&frame.payload).unwrap();
                let is_for = |path: &[u8]| fields.contains(&(b":path".to_vec(), path.to_vec()));
                let head = [(":status", "200"), ("content-length", "10")];
                if id > 1 && is_for(b"/leave") {
                    h2::frame(&mut out, h2::GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]);
                } else {
                    let count = 1 + usize::from(is_for(b"/sized"));
                    h2::headers(&mut out, id, &block(&head[..count]), false);
                }
                whole = (is_for(b"/late") || is_for(b"/never")).then_some(0);
                if is_for(b"/late") {
                    stream.write_all(&out).unwrap();
                    out.clear();
                    let _ = room.lock().unwrap().recv();
                    for id in [0, id] {
                        h2::frame(&mut out, h2::WINDOW_UPDATE, 0, id, &[0x40, 0, 0, 0]);
                    }
                }
            }
            if let Some(size) = whole.as_mut().filter(|_| frame.kind == h2::DATA) {
                *size += frame.payload.len();
                if frame.flags & h2::END != 0 {
                    h2::headers(&mut out, id, &block(&[("x-size", &size.to_string())]), true);
                }
            } else if frame.kind == h2::DATA {
                h2::frame(&mut out, h2::DATA, 0, id, &frame.payload);
                let size = u32::try_from(frame.payload.len()).unwrap().to_be_bytes();
                if size != [0; 4] {
                    h2::frame(&mut out, h2::WINDOW_UPDATE, 0, id, &size);
                }
                if frame.flags & h2::END != 0 {
                    let number = number.to_string();
                    let last = [("grpc-status", "0"), ("x-connection", &number)];
                    h2::headers(&mut out, id, &block(&last), true);
                }
            }
            if stream.write_all(&out).is_err() {
                break;
            }
        }
    };
    std::thread::spawn(move || {
        for (number, stream) in listener.incoming().flatten().enumerate() {
            let answer = answer.clone();
            std::thread::spawn(move || answer(stream, number));
        }
    });
    port
}
/// Both sides of a stream talk at the same time, a part of a body waits until the server has room
/// for it, and what is behind the answer gets to a client of HTTP/1.1. A server that takes no more
/// requests on a connection gets the next one on another, although nobody may repeat a POST that
/// the server could have seen.
#[test]
fn a_stream_goes_both_ways() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-streams-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), echo_in_frames(mpsc::channel().1));
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path body; upstream echo {{ server 127.0.0.1:{other}; keepalive 1; }}
        server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }} location / {{ grpc_pass grpc://echo; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    for (path, connection) in [("/a", 0), ("/sized", 0), ("/leave", 1)] {
        write!(
            stream,
            "POST {path} HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n"
        )
        .unwrap();
        // The next part goes out once all of the last one is back.
        let (mut got, mut buffer) = (String::new(), [0; 4096]);
        for (sent, back) in [
            ("8\r\nabcdefgh\r\n", "fgh\r\n"),
            ("2\r\nij\r\n", "2\r\nij\r\n"),
            ("0\r\n\r\n", "\r\n\r\n"),
        ] {
            stream.write_all(sent.as_bytes()).unwrap();
            let start = got.len();
            while !got[start..].contains(back) {
                let count = stream.read(&mut buffer).unwrap_or(0);
                assert!(count > 0, "{got}");
                got.push_str(std::str::from_utf8(&buffer[..count]).unwrap());
            }
        }
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        assert!(!got.contains("Content-Length"), "{got}");
        let end = format!("0\r\ngrpc-status: 0\r\nx-connection: {connection}\r\n\r\n");
        assert!(got.ends_with(&end), "{got}");
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A server whose answer began takes the rest of a body once it has room for that, and the client,
/// which had to wait, hears that it can send on. A server that never has room holds up nobody for
/// longer than grpc_send_timeout.
#[test]
fn a_body_goes_on_behind_the_head_of_the_answer() {
    use bu_http::h2::{self, hpack, Frame};
    const SIZE: usize = 1 << 20;
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-late-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let (gives, room) = mpsc::channel();
    let ([port], other) = (ports(), echo_in_frames(room));
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; http2 on;
        client_body_temp_path body; server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }}
        location / {{ grpc_pass 127.0.0.1:{other}; }}
        location /never {{ grpc_pass 127.0.0.1:{other}; grpc_send_timeout 1s; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    let connect = || {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let limit = Some(Duration::from_secs(60));
        stream.set_read_timeout(limit).unwrap();
        stream.set_write_timeout(limit).unwrap();
        stream
    };
    let is_timeout = |error: &std::io::Error| {
        use std::io::ErrorKind::{TimedOut, WouldBlock};
        matches!(error.kind(), TimedOut | WouldBlock)
    };
    for path in ["/late", "/never"] {
        let mut stream = connect();
        let head = "Host: x\r\nConnection: close\r\nTransfer-Encoding: chunked";
        write!(stream, "POST {path} HTTP/1.1\r\n{head}\r\n\r\n{SIZE:x}\r\n").unwrap();
        let body = [&vec![b'x'; SIZE][..], b"\r\n0\r\n\r\n"].concat();
        let mut sends = stream.try_clone().unwrap();
        let sender = std::thread::spawn(move || sends.write_all(&body));
        // The server has room once the head of its answer is here.
        let mut answer = vec![0; 15];
        stream.read_exact(&mut answer).unwrap();
        assert_eq!(answer, b"HTTP/1.1 200 OK");
        if path == "/late" {
            gives.send(()).unwrap();
        }
        let got = stream.read_to_end(&mut answer);
        assert!(!got.is_err_and(|error| is_timeout(&error)), "{path}");
        let sent = sender.join().unwrap();
        assert!(!sent.is_err_and(|error| is_timeout(&error)), "{path}");
        let end = format!("0\r\nx-size: {SIZE}\r\n\r\n");
        assert_eq!(answer.ends_with(end.as_bytes()), path == "/late");

        // The same over HTTP/2.
        let mut stream = connect();
        let (mut out, mut block) = (h2::PREFACE.to_vec(), Vec::new());
        h2::frame(&mut out, h2::SETTINGS, 0, 0, b"");
        let head = [(":method", "POST"), (":scheme", "http"), (":path", path)];
        for (name, value) in head.into_iter().chain([(":authority", "x")]) {
            hpack::encode(&mut block, name.as_bytes(), value.as_bytes());
        }
        h2::headers(&mut out, 1, &block, false);
        // What there is room for: on the connection, and on the stream.
        let (mut left, mut room) = (SIZE, [65535, 65535]);
        let mut decoder = hpack::Decoder::default();
        // Whether the server behind is told to have room, which is when its head is here and the
        // client can send nothing more.
        let (mut is_answered, mut is_told) = (false, path == "/never");
        let last = loop {
            let count = left.min(room[0]).min(room[1]).min(h2::FRAME);
            if count > 0 {
                left -= count;
                room = room.map(|room| room - count);
                let flags = if left == 0 { h2::END } else { 0 };
                h2::frame(&mut out, h2::DATA, flags, 1, &vec![b'x'; count]);
                continue;
            }
            stream.write_all(&std::mem::take(&mut out)).unwrap();
            if is_answered && !is_told {
                gives.send(()).unwrap();
                is_told = true;
            }
            let frame = Frame::read(&mut stream).expect("a frame in time");
            match frame.kind {
                h2::SETTINGS if frame.flags & h2::END == 0 => {
                    let first = frame.payload.chunks(6).find(|own| own[..2] == [0, 4]);
                    if let Some(own) = first {
                        let first = u32::from_be_bytes(own[2..].try_into().unwrap());
                        room[1] = room[1] + first as usize - 65535;
                    }
                }
                h2::WINDOW_UPDATE => {
                    let more = u32::from_be_bytes(frame.payload[..].try_into().unwrap());
                    room[usize::from(frame.stream != 0)] += more as usize;
                }
                h2::HEADERS => {
                    let fields = decoder.decode(&frame.payload).unwrap();
                    if frame.flags & h2::END != 0 {
                        break Some(fields);
                    }
                    is_answered = true;
                }
                h2::RST_STREAM => break None,
                _ => (),
            }
        };
        let size = (b"x-size".to_vec(), SIZE.to_string().into_bytes());
        assert_eq!(last, (path == "/late").then(|| vec![size]));
    }
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    let count = log.matches(" while sending request to upstream").count();
    assert_eq!(count, 2, "{log}");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// An application says itself when a request is over, whatever size its answer has: only then is
/// its connection free, and its answer good for a cache. What it warns of behind the head is too
/// late for another answer. An answer without a body does not wait for that end, so its connection
/// is not used again.
#[test]
fn an_application_says_when_a_request_is_over() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-over-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], app) = (ports(), application());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        fastcgi_cache_path cache keys_zone=c:1m; fastcgi_temp_path temp;
        client_body_temp_path body; upstream app {{ server 127.0.0.1:{app}; keepalive 1; }}
        fastcgi_keep_conn on; fastcgi_catch_stderr warning; fastcgi_param SCRIPT $uri;
        server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }}
        location /sized {{ fastcgi_pass app; }}
        location /bare {{ fastcgi_pass app; }}
        location /old {{ fastcgi_pass app; fastcgi_cache c; fastcgi_cache_key $uri;
            fastcgi_cache_revalidate on; add_header X-Cache $upstream_cache_status; }}
        location /sized/cut {{ fastcgi_pass app; fastcgi_cache c; fastcgi_cache_key $uri;
            add_header X-Cache $upstream_cache_status; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    // How many requests its connection had.
    let count = || {
        let answer = ask_for(port, "/sized", "").unwrap();
        answer.split("\r\n\r\n").nth(1).unwrap().to_owned()
    };
    let rest = |millis| std::thread::sleep(Duration::from_millis(millis));
    assert_eq!([count(), count()], ["1", "2"]);
    assert!(ask_for(port, "/bare", "").unwrap().contains(" 204 "));
    rest(400);
    assert_eq!(count(), "1");
    assert!(ask_for(port, "/old", "").unwrap().ends_with("\r\n\r\n2"));
    rest(2100);
    let answer = ask_for(port, "/old", "").unwrap();
    let is_right = answer.contains("X-Cache: REVALIDATED") && answer.ends_with("\r\n\r\n2");
    assert!(is_right, "{answer}");
    rest(400);
    assert_eq!(count(), "1");
    for _ in 0..2 {
        let answer = ask_for(port, "/sized/cut", "").unwrap();
        assert!(answer.contains("X-Cache: MISS"), "{answer}");
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// An application whose answer has no body can end the request late or never. Neither the request
/// that auth_request asked for nor the next one of the client waits for that.
#[test]
fn an_answer_without_a_body_holds_nobody_up() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-bare-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], app) = (ports(), application());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        fastcgi_temp_path temp; client_body_temp_path body;
        upstream app {{ server 127.0.0.1:{app} max_conns=1; keepalive 1; }}
        fastcgi_keep_conn on; fastcgi_param SCRIPT $uri;
        server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }}
        location /asks {{ auth_request /bare; fastcgi_pass app; }}
        location /bare {{ fastcgi_pass app; }}
        location /endless {{ fastcgi_pass app; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    for (requests, status) in [
        (
            "POST /asks HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 5\r\n\r\nhello",
            "HTTP/1.1 201 ",
        ),
        (
            "GET /endless HTTP/1.1\r\nHost: x\r\n\r\nGET /up HTTP/1.0\r\n\r\n",
            "HTTP/1.1 200 ",
        ),
    ] {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(requests.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("an answer");
        assert!(answer.contains(status), "{answer}");
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The location that has the request when its client leaves says whether it goes on, and while
/// auth_request has its say, that is the one of the question. A body that is here as a whole goes on
/// with its request.
#[test]
fn a_client_that_leaves_while_another_server_is_asked() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-asked-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], app) = (ports(), application());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{
        log_format own '$uri $request_method $status'; access_log access.log own;
        fastcgi_temp_path temp; client_body_temp_path body; fastcgi_param SCRIPT $uri;
        server {{ listen 127.0.0.1:{port};
        location /up {{ return 200 up; }}
        location /goes {{ auth_request /leave/goes; fastcgi_ignore_client_abort on;
            fastcgi_pass 127.0.0.1:{app}; }}
        location /ends {{ auth_request /leave/goes; fastcgi_pass 127.0.0.1:{app}; }}
        location /stops {{ auth_request /leave/stops; fastcgi_ignore_client_abort on;
            fastcgi_pass 127.0.0.1:{app}; }}
        location /leave {{ log_subrequest on; fastcgi_pass 127.0.0.1:{app}; }}
        location /leave/goes {{ log_subrequest on; fastcgi_ignore_client_abort on;
            fastcgi_pass 127.0.0.1:{app}; }}
        location /lost {{ error_page 404 /page; return 404; }}
        location /page {{ auth_request /leave/page; fastcgi_pass 127.0.0.1:{app}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    for path in ["/goes", "/ends", "/stops"] {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    for (path, body) in [
        ("/goes/whole", "Content-Length: 5\r\n\r\nhello"),
        ("/goes/part", "Content-Length: 6\r\n\r\nhello"),
        (
            "/goes/chunks",
            "Transfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n",
        ),
        ("/ends/whole", "Content-Length: 5\r\n\r\nhello"),
    ] {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(stream, "POST {path} HTTP/1.1\r\nHost: x\r\n{body}").unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    // The question of a page for an error has the method of that page.
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "POST /lost HTTP/1.0\r\n\r\n").unwrap();
    stream.read_to_string(&mut String::new()).unwrap();
    let log = || fs::read_to_string(folder.join("access.log")).unwrap();
    let lines = [
        "/goes GET 201\n",
        "/leave/goes GET 204\n/ends GET 499\n",
        "/stops GET 499\n",
        "/goes/whole POST 201\n",
        "/goes/part POST 400\n",
        "/goes/chunks POST 201\n",
        "/ends/whole POST 499\n",
        "/leave/page GET 204\n",
    ];
    wait_for("the log", || lines.iter().all(|line| log().contains(line)));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A server that gives ranges of 0123456789, which is another file behind the first slice where
/// the path says so, or whose second slice is cut short.
fn changing() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = |mut stream: TcpStream| {
        let mut got = String::new();
        let mut room = [0; 4096];
        while !got.contains("\r\n\r\n") {
            match stream.read(&mut room) {
                Ok(count) if count > 0 => got += &String::from_utf8_lossy(&room[..count]),
                _ => return,
            }
        }
        let range = got.split("Range: bytes=").nth(1).unwrap();
        let (start, rest) = range.split_once('-').unwrap();
        let start: usize = start.parse().unwrap();
        let end: usize = rest.split("\r\n").next().unwrap().parse().unwrap();
        let end = end.min(9);
        let is_other = |what: &str| start > 0 && got.contains(what);
        let tag = match got.contains("/time") {
            true => String::new(),
            false => format!("ETag: \"{}\"\r\n", u8::from(is_other("/tag"))),
        };
        let _ = write!(
            stream,
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\n{tag}\
             Last-Modified: Wed, 02 Dec 2026 10:00:0{} GMT\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            10 + u8::from(is_other("/size")),
            u8::from(is_other("/time")),
            end + 1 - start,
        );
        let end = if is_other("/short") { start + 1 } else { end };
        let _ = stream.write_all(&b"0123456789"[start..=end]);
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

/// A client gets the slices of one file, or an answer that breaks off, but never the parts of two
/// files, or one with a hole. And it gets the whole file where it cannot have a range of it.
#[test]
fn slices_are_of_one_file() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-slices-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ([port], other) = (ports(), changing());
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off; slice 4;
        client_body_temp_path bodies; proxy_temp_path answers;
        proxy_set_header Range $slice_range;
        server {{ listen 127.0.0.1:{port};
        location / {{ proxy_pass http://127.0.0.1:{other}; }}
        location /no-ranges {{ max_ranges 0; proxy_pass http://127.0.0.1:{other}; }}
        location /framed {{ add_before_body /told; add_after_body /packed.txt; addition_types *;
        gzip_http_version 1.0; proxy_pass http://127.0.0.1:{other}; }}
        location /told {{ return 200 '[$http_range$http_accept_encoding$http_if_none_match]'; }}
        location /packed.txt {{ root .; gzip_static on; gzip_http_version 1.0; }} }} }}"
    );
    let mut packer = bu_flate::GzipPacker::new(6);
    fs::write(folder.join("packed.txt"), "<").unwrap();
    let packed = packer.pack(b"<", true).unwrap();
    fs::write(folder.join("packed.txt.gz"), packed).unwrap();
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    for (path, fields, body) in [
        ("/same", "", "0123456789"),
        ("/same", "Range: bytes=5-8\r\n", "5678"),
        ("/no-ranges", "Range: bytes=5-8\r\n", "0123456789"),
        // What is about the whole answer is not about the texts around it.
        (
            "/framed",
            "Range: bytes=5-8\r\nAccept-Encoding: gzip\r\nIf-None-Match: \"5\"\r\n",
            "[]0123456789<",
        ),
        ("/tag", "", "0123"),
        ("/time", "", "0123"),
        ("/size", "", "0123"),
        ("/short", "", "012345"),
    ] {
        let answer = ask_for(port, path, fields).unwrap();
        let end = format!("\r\n\r\n{body}");
        assert!(answer.ends_with(&end), "{path} {fields}: {answer}");
    }
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    for text in [
        "etag mismatch",
        "last modified time mismatch",
        "size mismatch",
    ] {
        assert!(log.contains(text), "{log}");
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A server that takes a while, and gives the answer for the head that it got.
fn pausing(answer: impl Fn(&str) -> (Duration, Vec<u8>) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = std::sync::Arc::new(answer);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = std::sync::Arc::clone(&answer);
            std::thread::spawn(move || {
                let (mut got, mut room) = (String::new(), [0; 4096]);
                while !got.contains("\r\n\r\n") {
                    match stream.read(&mut room) {
                        Ok(count) if count > 0 => got += &String::from_utf8_lossy(&room[..count]),
                        _ => return,
                    }
                }
                let (pause, bytes) = answer(&got);
                std::thread::sleep(pause);
                let _ = stream.write_all(&bytes);
            });
        }
    });
    port
}

/// The only worker still has time for others while a client that waited for a slice in a cache reads
/// nothing, and while the text ahead of a page comes later than the page.
#[test]
fn a_client_that_waits_holds_up_no_other() {
    const SIZE: usize = 32 << 20;
    const PART: usize = 1 << 20;
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-waits-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let other = pausing(|head| {
        let answer = |fields: &str, body: &[u8]| {
            let size = body.len();
            let head = format!("HTTP/1.1 {fields}Content-Length: {size}\r\n\r\n");
            [head.as_bytes(), body].concat()
        };
        let page = "200 OK\r\nContent-Type: text/html\r\n";
        if head.starts_with("GET /text") {
            return (Duration::from_secs(3), answer(page, b"text"));
        }
        if head.starts_with("GET /page") {
            return (Duration::ZERO, answer(page, &vec![b'p'; PART]));
        }
        let range = head.split("Range: bytes=").nth(1).unwrap();
        let start: usize = range.split('-').next().unwrap().parse().unwrap();
        let end = start + PART;
        let fields = format!(
            "206 Partial Content\r\nETag: \"1\"\r\nContent-Range: bytes {start}-{}/{SIZE}\r\n",
            end - 1
        );
        let pause = Duration::from_millis(if start == 0 { 300 } else { 0 });
        (pause, answer(&fields, &vec![b's'; PART]))
    });
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers;
        proxy_cache_path kept keys_zone=kept:1m;
        server {{ listen 127.0.0.1:{port};
        location / {{ return 200 here; }}
        location /slices {{ slice 1m; proxy_set_header Range $slice_range; proxy_cache kept;
        proxy_cache_key $slice_range; proxy_cache_valid 206 1h; proxy_cache_lock on;
        proxy_pass http://127.0.0.1:{other}; }}
        location /page {{ add_before_body /text; proxy_read_timeout 1;
        proxy_pass http://127.0.0.1:{other}; }}
        location /text {{ proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    let body = |path: &'static str| {
        std::thread::spawn(move || {
            let answer = ask_for(port, path, "").unwrap();
            answer.split_once("\r\n\r\n").unwrap().1.to_owned()
        })
    };
    let first = body("/slices");
    std::thread::sleep(Duration::from_millis(100));
    let mut idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
    idle.write_all(b"GET /slices HTTP/1.0\r\n\r\n").unwrap();
    assert!(first.join().unwrap() == "s".repeat(SIZE));
    let page = body("/page");
    std::thread::sleep(Duration::from_millis(1500));
    let begun = Instant::now();
    assert_eq!(ask(port).unwrap(), "here");
    assert!(begun.elapsed() < Duration::from_secs(1));
    assert!(page.join().unwrap() == "text".to_owned() + &"p".repeat(PART));
    idle.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut rest = Vec::new();
    idle.read_to_end(&mut rest).unwrap();
    assert!(rest.ends_with(&vec![b's'; SIZE]));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The only worker still has time for others while servers send interim heads without an end, over
/// HTTP and as an application.
#[test]
fn heads_without_an_end_hold_up_no_other() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-interim-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let endless = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = endless.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in endless.incoming().flatten() {
            std::thread::spawn(move || {
                let heads = b"HTTP/1.1 100 Continue\r\n\r\n".repeat(20_000);
                while stream.write_all(&heads).is_ok() {}
            });
        }
    });
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; uwsgi_temp_path answers;
        scgi_temp_path answers; server {{ listen 127.0.0.1:{port};
        location / {{ return 200 here; }}
        location /http {{ proxy_pass http://{to}; }}
        location /uwsgi {{ uwsgi_pass {to}; }}
        location /scgi {{ scgi_pass {to}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    for path in ["/http", "/uwsgi", "/scgi"] {
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(client, "GET {path} HTTP/1.0\r\n\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        for _ in 0..3 {
            assert_eq!(ask(port).unwrap(), "here", "{path}");
        }
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// An application of uwsgi that has to show who it is can still be cut short by someone in between,
/// since it ends TLS without a word. No cache keeps an answer that could be such a part. And the
/// application hears of no body that stays here, for which it would wait.
#[test]
fn an_answer_that_may_be_cut_is_not_kept() {
    struct One(Rc<Site>);
    impl Sites for One {
        fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
            Some(Rc::clone(&self.0))
        }
    }
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-uwsgi-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let input = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");
    fs::copy(Path::new(input).join("one.pem"), folder.join("one.pem")).unwrap();
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = behind.local_addr().unwrap();
    // The answer to each request is the CONTENT_LENGTH that came. Its path says how it ends.
    std::thread::spawn(move || {
        let certificate = include_bytes!("../../batteries/web-server/input/one.pem");
        let key = include_bytes!("../../batteries/web-server/input/one.key");
        let own = Rc::new(Identity::read(certificate, key).unwrap());
        let site = One(Rc::new(Site::new(vec![(own, None)])));
        for mut stream in behind.incoming().flatten() {
            let (mut tls, mut room) = (server::Server::default(), [0; 4096]);
            // The block of parameters, once all of it is here.
            let block = |got: &[u8]| {
                let size = u16::from_le_bytes([*got.get(1)?, *got.get(2)?]);
                Some(got.get(4..4 + usize::from(size))?.to_vec())
            };
            while block(&tls.plain).is_none() {
                let count = stream.read(&mut room).unwrap_or(0);
                if count == 0 || tls.take(&room[..count], &site).is_err() {
                    break;
                }
                stream.write_all(&tls.out).unwrap();
                tls.out.clear();
            }
            let mut words = Vec::new();
            let block = block(&tls.plain).unwrap_or_default();
            let mut rest = &block[..];
            while let Some((size, more)) = rest.split_at_checked(2) {
                let size = u16::from_le_bytes([size[0], size[1]]);
                let (word, more) = more.split_at(size.into());
                words.push(String::from_utf8(word.into()).unwrap());
                rest = more;
            }
            let value = |name: &str| {
                let place = words.iter().step_by(2).position(|word| word == name);
                place.map_or("none", |place| &words[2 * place + 1])
            };
            let (path, length) = (value("PATH"), value("CONTENT_LENGTH"));
            let sized = match path {
                "/sized" => format!("Content-Length: {}\r\n", length.len()),
                _ => String::new(),
            };
            let answer = format!("HTTP/1.1 200 OK\r\n{sized}\r\n{length}");
            if tls.send(answer.as_bytes(), answer.len()).is_ok() && path == "/ended" {
                tls.close();
            }
            let _ = stream.write_all(&tls.out);
        }
    });
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; uwsgi_temp_path answers;
        uwsgi_cache_path cache keys_zone=c:1m; uwsgi_cache_key $uri; uwsgi_cache_valid 1h;
        uwsgi_ssl_verify on; uwsgi_ssl_name one.test; uwsgi_ssl_trusted_certificate one.pem;
        uwsgi_param PATH $uri; uwsgi_param CONTENT_LENGTH $content_length;
        add_header X-Cache $upstream_cache_status;
        server {{ listen 127.0.0.1:{port}; location /up {{ return 200 up; }}
        location / {{ uwsgi_cache c; uwsgi_pass suwsgi://{to}; }}
        location /body {{ uwsgi_pass suwsgi://{to}; }}
        location /none {{ uwsgi_pass_request_body off; uwsgi_pass suwsgi://{to}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask_for(port, "/up", "").is_some());
    for (path, second) in [("/cut", "MISS"), ("/ended", "HIT"), ("/sized", "HIT")] {
        for cache in ["MISS", second] {
            let answer = ask_for(port, path, "").unwrap();
            let is_right = answer.starts_with("HTTP/1.1 200 ")
                && answer.contains(&format!("X-Cache: {cache}\r\n"))
                && answer.ends_with("\r\n\r\n");
            assert!(is_right, "{path} {cache}: {answer}");
        }
    }
    for (path, length) in [("/body", "5"), ("/none", "")] {
        let answer = ask_for(port, path, "Content-Length: 5\r\n\r\nhello").unwrap();
        assert!(
            answer.ends_with(&format!("\r\n\r\n{length}")),
            "{path}: {answer}"
        );
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// What clients write and delete stays where the configuration has it, and nothing that they do
/// loses a file that they did not name.
#[test]
fn files_of_clients_keep_to_their_folder() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-dav-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    for name in ["site/up/dir/in", "site/up/closed", "elsewhere"] {
        let path = folder.join(name);
        fs::create_dir_all(&path).unwrap();
        // The workers of root have another user.
        for path in path.ancestors().take_while(|path| *path != folder) {
            fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
        }
    }
    let old = ["site/up/file", "site/up/dir/in/x", "elsewhere/kept"];
    for name in old {
        fs::write(folder.join(name), name).unwrap();
    }
    std::os::unix::fs::symlink("../../../elsewhere", folder.join("site/up/dir/link")).unwrap();
    let ([port], silent) = (ports(), TcpListener::bind("127.0.0.1:0").unwrap());
    let to = silent.local_addr().unwrap();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers; client_body_buffer_size 1k;
        server {{ listen 127.0.0.1:{port}; root site; client_max_body_size 1m;
        location /up/ {{ dav_methods PUT DELETE COPY MOVE; error_page 413 = @more; }}
        location @more {{ dav_methods PUT; }}
        location /up/closed/ {{ deny all; }}
        location /bodies/ {{ root .; dav_methods PUT DELETE MKCOL MOVE; }}
        location ~ x[.]run$ {{ proxy_pass http://{to}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    let begin = |line: &str, fields: &str| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let limit = Some(Duration::from_secs(10));
        stream.set_read_timeout(limit).unwrap();
        write!(stream, "{line} HTTP/1.1\r\nHost: x\r\n{fields}\r\n").unwrap();
        stream
    };
    let status = |line: &str, fields: &str| {
        let mut head = [0; 12];
        begin(line, fields).read_exact(&mut head).unwrap();
        String::from_utf8_lossy(&head[9..]).into_owned()
    };
    // An upload that breaks off, and one that is refused with a page that has the file.
    let mut stream = begin("PUT /up/file", "Content-Length: 9999\r\n");
    stream.write_all(&[b'x'; 5000]).unwrap();
    wait_for("a file for the body", || {
        fs::read_dir(folder.join("bodies")).unwrap().count() == 1
    });
    // Where clients can change that folder, they can delete the file. None can take it before all of
    // it is there, or put something in its place, which would go with the upload.
    let body = fs::read_dir(folder.join("bodies")).unwrap().next();
    let body = body.unwrap().unwrap().file_name().into_string().unwrap();
    let take = format!("MOVE /bodies/{body}");
    assert_eq!(status(&take, "Destination: /bodies/public\r\n"), "403");
    assert_eq!(status(&format!("DELETE /bodies/{body}"), ""), "204");
    assert_eq!(status(&format!("MKCOL /bodies/{body}/"), ""), "403");
    fs::create_dir(folder.join("bodies").join(&body)).unwrap();
    drop(stream);
    let mut stream = begin("PUT /up/file", "Content-Length: 9999\r\n");
    stream.write_all(&[b'x'; 5000]).unwrap();
    wait_for("a file for the next body", || {
        fs::read_dir(folder.join("bodies")).unwrap().count() == 2
    });
    drop(stream);
    wait_for("the end of it", || {
        fs::read_dir(folder.join("bodies")).unwrap().count() == 1
    });
    fs::remove_dir(folder.join("bodies").join(body)).unwrap();
    assert_eq!(status("PUT /up/file", "Content-Length: 9999999\r\n"), "500");
    for (from, to, code) in [
        ("file", "/up/file", "403"),
        ("file", "/up/closed/file", "403"),
        ("file", "/up/.//closed/file", "403"),
        ("file", "/up/x%2Erun", "403"),
        ("file", "/up/%2e%2e/file", "400"),
        ("file", "/up/..%2ffile", "400"),
        ("file", "http://y/up/new", "400"),
        ("dir/", "/up/dir/in/", "403"),
        ("dir/in/", "/up/dir/", "403"),
        ("dir/link/", "/up/dir/", "403"),
    ] {
        for method in ["COPY", "MOVE"] {
            let code = match (method, from, to) {
                ("MOVE", "file", "/up/file") => "204",
                _ => code,
            };
            let got = status(
                &format!("{method} /up/{from}"),
                &format!("Destination: {to}\r\n"),
            );
            assert_eq!(got, code, "{method} {from} {to}");
        }
    }
    for name in old {
        assert_eq!(fs::read_to_string(folder.join(name)).unwrap(), name);
    }
    let undone = folder.join("site/up/dir/.teapot-2");
    fs::create_dir(&undone).unwrap();
    fs::set_permissions(&undone, fs::Permissions::from_mode(0o777)).unwrap();
    for name in ["site/up/dir/.teapot-1", "site/up/dir/.teapot-2/x"] {
        fs::write(folder.join(name), "").unwrap();
    }
    // No client gives a name that the server has for what is not done, or takes what has one, and a
    // copy goes without one that was left behind.
    for (line, fields) in [
        ("PUT /up/.teapot-1-0000000000", "Content-Length: 0\r\n"),
        ("PUT /up/.Teapot-1/x", "Content-Length: 0\r\n"),
        ("COPY /up/file", "Destination: /up/%2eteapot-1\r\n"),
        ("MOVE /up/file", "Destination: /up/.teapot-1\r\n"),
        ("COPY /up/dir/.teapot-1", "Destination: /up/public\r\n"),
        ("MOVE /up/dir/.teapot-1", "Destination: /up/public\r\n"),
        ("MOVE /up/dir/.teapot-2/x", "Destination: /up/public\r\n"),
        ("MOVE /up/dir/.teapot-2/", "Destination: /up/public/\r\n"),
    ] {
        assert_eq!(status(line, fields), "403", "{line}");
    }
    // A copy has what a link leads to. Without the folder, that is still there.
    assert_eq!(status("COPY /up/dir/", "Destination: /up/new/\r\n"), "201");
    assert_eq!(status("DELETE /up/dir/", ""), "204");
    assert!(!folder.join("site/up/new/.teapot-1").exists());
    for name in ["site/up/new/link/kept", "elsewhere/kept"] {
        assert_eq!(
            fs::read_to_string(folder.join(name)).unwrap(),
            "elsewhere/kept"
        );
    }
    // Nothing of a folder goes where not all of it can, and a copy can have none of what is in it.
    let shut = folder.join("site/up/new/shut");
    fs::create_dir(&shut).unwrap();
    fs::write(shut.join("x"), "shut").unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o555)).unwrap();
    let fields = "Depth: 0\r\nDestination: /up/new/\r\n";
    let bare = "Depth: 0\r\nDestination: /up/bare/\r\n";
    assert_eq!(status("COPY /up/new/", bare), "201");
    assert_eq!(status("COPY /up/bare/", fields), "403");
    for (name, text) in [("link/kept", "elsewhere/kept"), ("shut/x", "shut")] {
        let path = folder.join("site/up/new").join(name);
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(status("COPY /up/bare/", fields), "201");
    for name in ["new", "bare"] {
        let path = folder.join("site/up").join(name);
        assert_eq!(fs::read_dir(path).unwrap().count(), 0, "{name}");
    }
    assert_eq!(status("DELETE /up/bare/", ""), "204");
    let left = fs::read_dir(folder.join("site/up")).unwrap();
    let mut left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["closed", "file", "new"]);
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// Whole answers of another server become files, below the folder that proxy_store names, also after
/// their client has left. And the body of a request is in a file, for a program that reads it there.
/// Two servers that answer only once both are asked, a value that is too large for a variable, and
/// what is behind it. A slow value behind a fast part, in a page that does not come in one piece, and
/// a block for a part that fails where pages have no commands.
#[test]
fn parts_of_a_page_come_at_the_same_time() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-page-{}", std::process::id()));
    fs::create_dir_all(folder.join("site")).unwrap();
    let both = std::sync::Barrier::new(2);
    let other = pausing(move |head| {
        let mut pause = Duration::ZERO;
        let body = match head.split(' ').nth(1) {
            Some("/both") => {
                both.wait();
                "b".into()
            }
            Some("/slow") => {
                pause = Duration::from_millis(300);
                "slow".into()
            }
            Some("/fast") => "fast ".into(),
            _ => "l".repeat(200),
        };
        let size = body.len();
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{body}");
        (pause, answer.into_bytes())
    });
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        default_type text/html; proxy_temp_path answers; client_body_temp_path bodies;
        server {{ listen 127.0.0.1:{port}; root site; ssi on; subrequest_output_buffer_size 100;
        location = / {{ return 200 here; }}
        location /at/ {{ proxy_pass http://127.0.0.1:{other}/; }}
        location /none {{ ssi off; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let part = |name: &str, more: &str| format!("<!--# include virtual=\"/at/{name}\"{more} -->");
    let both = part("both", "");
    fs::write(folder.join("site/both"), format!("1{both}2{both}3")).unwrap();
    let large = part("large", " set=\"value\"");
    fs::write(folder.join("site/large"), format!("1{large}2")).unwrap();
    let (fast, slow) = (part("fast", ""), part("slow", " set=\"v\""));
    let echo = "<!--# echo var=\"v\" -->";
    let page = format!("{fast}{slow}{echo}{}", " ".repeat(1 << 17));
    fs::write(folder.join("site/slow"), page).unwrap();
    // The end of a block that is not shown shows nothing behind it.
    let block = format!("<!--# block name=\"b\" -->[{echo}]<!--# endblock -->");
    let set = "<!--# set var=\"v\" value=\"V\" -->";
    let hidden = format!("<!--# if expr=\"\" -->{block}hidden<!--# endif -->");
    let stub = "<!--# include virtual=\"/none\" stub=\"b\" -->";
    fs::write(
        folder.join("site/stub"),
        format!("{set}{hidden}{block}{stub}."),
    )
    .unwrap();
    // A block that is too large is none, and what is hidden in it or behind it stays hidden.
    let long = " ".repeat(1 << 20);
    let hidden = "<!--# if expr=\"\" -->hidden<!--# endif -->";
    let large =
        format!("1<!--# block name=\"b\" -->{long}{hidden}<!--# endblock -->2{hidden}{stub}3");
    fs::write(folder.join("site/block"), large).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    let fault = "[an error occurred while processing the directive]";
    let answer = ask_for(port, "/block", "").unwrap();
    let wanted = format!("\r\n\r\n1{fault}2{fault}3");
    assert!(answer.ends_with(&wanted), "{}", answer.len());
    let answer = ask_for(port, "/both", "").unwrap();
    assert!(answer.ends_with("\r\n\r\n1b2b3"), "{answer}");
    let answer = ask_for(port, "/slow", "").unwrap();
    assert!(answer.trim_end().ends_with("\r\n\r\nfast slow"), "{answer}");
    let answer = ask_for(port, "/stub", "").unwrap();
    assert!(answer.ends_with("\r\n\r\n[V]."), "{answer}");
    let answer = ask_for(port, "/large", "").unwrap();
    assert!(answer.ends_with("\r\n\r\n1"), "{answer}");
    let log = fs::read_to_string(folder.join("error.log")).unwrap();
    assert!(log.contains("too big subrequest response: 200"), "{log}");
    assert!(
        log.contains("the text of the \"b\" block is too long"),
        "{log}"
    );
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn answers_become_files() {
    let _turn = TURN.lock();
    let folder = std::env::temp_dir().join(format!("teapot-store-{}", std::process::id()));
    fs::create_dir_all(folder.join("site/at/folder")).unwrap();
    let other = pausing(|head| {
        let path = head.split(' ').nth(1).unwrap();
        let (pause, size, body) = match path.rsplit('=').next().unwrap() {
            "cut" => (0, 99, "a part"),
            "late" => (500, 4, "late"),
            "file" => {
                let name = head.split("X-File: ").nth(1).unwrap();
                let body = fs::read_to_string(name.lines().next().unwrap()).unwrap();
                assert_eq!(body, "body");
                (0, 4, "read")
            }
            _ => (0, 5, "whole"),
        };
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{body}");
        (Duration::from_millis(pause), answer.into_bytes())
    });
    let [port] = ports();
    let text = format!(
        "daemon off; pid pid; error_log error.log; events {{}} http {{ access_log off;
        client_body_temp_path bodies; proxy_temp_path answers;
        server {{ listen 127.0.0.1:{port}; location / {{ return 200 here; }}
        location /at/ {{ proxy_store site/at/$arg_to; proxy_pass http://127.0.0.1:{other}; }}
        location /body/ {{ client_body_in_file_only on; proxy_set_header X-File $request_body_file;
        proxy_pass_request_body off; proxy_pass http://127.0.0.1:{other}; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Server::new(&folder);
    wait_for("the start", || ask(port).is_some());
    let names = |path: &str| {
        let list = fs::read_dir(folder.join(path)).unwrap();
        let mut list: Vec<_> = list.map(|entry| entry.unwrap().file_name()).collect();
        list.sort();
        list
    };
    let file = |path: &str| fs::read_to_string(folder.join("site/at").join(path)).ok();
    for to in [
        "one",
        "a/b/two",
        "../out",
        "a/../../out",
        "folder",
        ".teapot-1",
        "",
    ] {
        let answer = ask_for(port, &format!("/at/?to={to}&how=whole"), "").unwrap();
        assert!(answer.ends_with("\r\n\r\nwhole"), "{to}: {answer}");
    }
    assert_eq!(names("site"), ["at"]);
    assert_eq!(names("site/at"), ["a", "folder", "one"]);
    assert_eq!(file("a/b/two").as_deref(), Some("whole"));
    // What is there stays until another answer is whole.
    fs::write(folder.join("site/at/one"), "before").unwrap();
    ask_for(port, "/at/?to=one&how=cut", "").unwrap();
    assert_eq!(file("one").as_deref(), Some("before"));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "GET /at/?to=one&how=late HTTP/1.0\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    drop(stream);
    wait_for("the file", || file("one").as_deref() == Some("late"));
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = "POST /body/?how=file HTTP/1.0\r\nContent-Length: 4\r\n\r\n";
    stream
        .write_all(&[head, "body"].concat().into_bytes())
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("\r\n\r\nread"), "{answer}");
    let [body] = &names("bodies")[..] else {
        panic!("no file, or more than one");
    };
    let body = folder.join("bodies").join(body);
    assert_eq!(fs::read_to_string(body).unwrap(), "body");
    assert!(names("answers").is_empty());
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}
