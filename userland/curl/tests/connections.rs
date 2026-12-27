//! Connections the suite's sandbox has no peer for: IPv6 loopback, Unix
//! sockets, and uploads that fill every buffer on the way.
use bu_http::h2::{self, hpack, Frame};
use bu_http3::server::Server;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream},
    os::unix::net::UnixListener,
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc::Receiver,
        Arc, Barrier,
    },
    thread::{self, JoinHandle},
    time::Duration,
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
    reply(stream, "200 OK\r\nContent-Length: 3\r\n\r\nok\n")
}
fn reply<S: Read + Write>(stream: S, text: &str) -> Vec<String> {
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
    let text = format!("HTTP/1.1 {text}");
    stream.get_mut().write_all(text.as_bytes()).unwrap();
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
    // Linux can take one more part after five seconds, and then five more pass.
    let own = ["-m", "30", "--http2-prior-knowledge"];
    let done = curl(&[&own[..], &["--data-binary", &data, url]].concat());
    std::fs::remove_file(&path).unwrap();
    done
}

/// A server that sends each part back before it reads the next one.
fn echo() -> (String, JoinHandle<()>) {
    serve(|mut stream| {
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
    })
}
/// The reply takes the place of the file while the file is still on its way.
#[test]
fn a_file_goes_out_whole_when_the_reply_replaces_it() {
    let body: Vec<u8> = (0..4 << 20).map(|n| (n / 999) as u8).collect();
    let dir = std::env::temp_dir().join(format!("curl-photo-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("photo");
    let name = path.to_str().unwrap();
    let form = format!("file=@{name}");
    // Before the first transfer, this way to the same file is not there yet.
    let round = dir.join("new/../photo");
    let round = round.to_str().unwrap();
    for (args, to) in [
        (["-T", name], round),
        (["-T", name], name),
        (["-F", &form], name),
    ] {
        let (url, peer) = echo();
        std::fs::write(&path, &body).unwrap();
        let own = ["--http2-prior-knowledge", "--create-dirs", "-o", to, &url];
        let done = curl(&[&args[..], &own].concat());
        assert_eq!(done.status.code(), Some(0), "{done:?}");
        let back = std::fs::read(&path).unwrap();
        let head = back.windows(4).position(|w| w == b"\r\n\r\n");
        let start = head.filter(|_| args[0] == "-F").map_or(0, |at| at + 4);
        assert!(back[start..].starts_with(&body), "{args:?}");
        peer.join().unwrap();
    }
    // Nothing else is there.
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(dir.join("new")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

/// A server that is too busy, and then says that nothing changed.
#[test]
fn a_file_stays_when_only_a_later_try_finds_it_current() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        for text in [
            "503 Busy\r\nConnection: close\r\nContent-Length: 5\r\n\r\nbusy\n",
            "304 Same\r\n\r\n",
        ] {
            reply(listener.accept().unwrap().0, text);
        }
    });
    let path = std::env::temp_dir().join(format!("curl-cache-{}", std::process::id()));
    std::fs::write(&path, "kept\n").unwrap();
    let name = path.to_str().unwrap();
    let done = curl(&[
        "--retry",
        "1",
        "--retry-delay",
        "1",
        "-z",
        name,
        "-o",
        name,
        &url,
    ]);
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept\n");
    std::fs::remove_file(&path).unwrap();
    peer.join().unwrap();
}

/// The body of an error can take all the time that there was for another try.
#[test]
fn an_error_counts_when_the_time_for_another_try_is_over() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        reply(&stream, "503 Busy\r\nContent-Length: 5\r\n\r\n");
        thread::sleep(Duration::from_millis(1200));
        stream.write_all(b"busy\n").unwrap();
    });
    let path = std::env::temp_dir().join(format!("curl-late-{}", std::process::id()));
    std::fs::write(&path, "kept\n").unwrap();
    let name = path.to_str().unwrap();
    let retry = ["--fail-with-body", "--retry", "1", "--retry-max-time", "1"];
    let done = curl(&[&retry[..], &["-z", name, "-o", name, &url]].concat());
    assert_eq!(done.status.code(), Some(22), "{done:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept\n");
    std::fs::remove_file(&path).unwrap();
    peer.join().unwrap();
}

/// The cookies and the Host of the command line go along when a redirect leads the same host
/// to TLS.
#[test]
fn a_redirect_to_tls_takes_the_cookies_to_the_same_host_alone() {
    for (host, tls, own) in [
        ("127.0.0.1", true, true),
        ("127.0.0.1", false, false),
        ("localhost", true, false),
    ] {
        let next = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = next.local_addr().unwrap().port();
        let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/", first.local_addr().unwrap());
        let peer = thread::spawn(move || {
            let scheme = if tls { "https" } else { "http" };
            let place = format!("Location: {scheme}://{host}:{port}/");
            let text = format!("302 Found\r\n{place}\r\nContent-Length: 0\r\n\r\n");
            reply(first.accept().unwrap().0, &text);
            let there = next.accept().unwrap().0;
            match tls {
                true => {
                    let site = bu_tls::fixture::Site::default();
                    answer(bu_tls::fixture::accept(there, &site).unwrap())
                }
                false => answer(there),
            }
        });
        let known = format!("localhost:{port}:127.0.0.1");
        let own_fields = ["-b", "a=1", "-H", "Host: site.test", "-u", "me:word"];
        let more = ["-kL", "--resolve", &known, &url];
        let done = curl(&[&own_fields[..], &more].concat());
        assert_eq!(done.stdout, b"ok\n", "{done:?}");
        let lines = peer.join().unwrap();
        let has = |line: &str| lines.iter().any(|own| own == line);
        assert_eq!(has("Cookie: a=1"), own, "{lines:?}");
        assert_eq!(has("Host: site.test"), own, "{lines:?}");
        assert!(
            !lines.iter().any(|own| own.starts_with("Authorization")),
            "{lines:?}"
        );
    }
}

/// A server can end a connection between two transfers, also after a last word.
#[test]
fn a_failure_ends_a_transfer_that_waits_for_its_server() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let place = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let mut waiting = Vec::new();
        for _ in 0..3 {
            let mut stream = listener.accept().unwrap().0;
            // The request comes in one part.
            let mut request = [0; 4096];
            let size = stream.read(&mut request).unwrap();
            let verb = request[..size].split(|b| *b == b' ').next().unwrap();
            waiting.push((verb.to_vec(), stream));
        }
        waiting.sort_by(|a, b| a.0.cmp(&b.0));
        // This one is in the pause ahead of its next try when the others end.
        let busy = b"HTTP/1.1 503 No\r\nRetry-After: 30\r\nContent-Length: 0\r\n\r\n";
        waiting[0].1.write_all(busy).unwrap();
        thread::sleep(Duration::from_millis(500));
        let reply = b"HTTP/1.1 500 No\r\nContent-Length: 0\r\n\r\n";
        waiting[1].1.write_all(reply).unwrap();
        // This one gets no reply, and curl ends it.
        let _ = waiting[2].1.read(&mut [0]);
    });
    let url = format!("http://{place}/");
    let begin = std::time::Instant::now();
    let again = ["-f", "--retry", "3", "--retry-all-errors", "-X"];
    let args = [
        &["-Z", "--fail-early"],
        &again[..],
        &["BUSY", &url, "--next", "-f", "-X", "FAILS", &url, "--next"],
        &again,
        &["WAITS", &url],
    ];
    let done = curl(&args.concat());
    let errors = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(22), "{errors}");
    // Neither of the others tries again.
    assert_eq!(errors.matches("(42)").count(), 2, "{errors}");
    // Well before the limit of -m.
    assert!(begin.elapsed() < Duration::from_secs(8));
    peer.join().unwrap();
}

#[test]
fn a_connection_that_ended_takes_no_transfer() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        for pings in [false, true, false] {
            let mut stream = listener.accept().unwrap().0;
            stream.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
            let mut out = Vec::new();
            h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
            stream.write_all(&out).unwrap();
            while Frame::read(&mut stream).unwrap().kind != h2::HEADERS {}
            let (mut block, mut out) = (Vec::new(), Vec::new());
            hpack::encode(&mut block, b":status", b"200");
            h2::headers(&mut out, 1, &block, false);
            h2::frame(&mut out, h2::DATA, h2::END, 1, b"ok\n");
            stream.write_all(&out).unwrap();
            thread::sleep(std::time::Duration::from_millis(100));
            if pings {
                const PING: u8 = 6;
                let mut out = Vec::new();
                h2::frame(&mut out, PING, 0, 0, &[0; 8]);
                stream.write_all(&out).unwrap();
            }
        }
    });
    let own = ["--http2-prior-knowledge", "--rate", "2/s"];
    let done = curl(&[&own[..], &[&url, &url, &url]].concat());
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    assert_eq!(done.stdout, b"ok\nok\nok\n");
    peer.join().unwrap();
}

#[test]
fn a_connection_of_another_protocol_takes_no_transfer() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut first = listener.accept().unwrap().0;
        let reply = b"HTTP/1.1 101 Go\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
        first.write_all(reply).unwrap();
        // The first connection stays open.
        answer(listener.accept().unwrap().0);
    });
    let own = ["-m", "1", "-H", "Upgrade: websocket", "-I", "-X", "GET"];
    let done = curl(&[&own[..], &[&url, &url]].concat());
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    assert!(
        String::from_utf8_lossy(&done.stdout).contains("200 OK"),
        "{done:?}"
    );
    peer.join().unwrap();
}

#[test]
fn an_upload_does_not_wait_for_a_server_that_waits() {
    let (url, peer) = echo();
    let body: Vec<u8> = (0..LARGE).map(|n| (n / 999) as u8).collect();
    let done = upload("echo", &body, &url);
    let error = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(0), "{error}");
    assert!(done.stdout == body);
    peer.join().unwrap();
}

/// The server takes what its first window allows of a body, says something, and
/// goes away.
#[test]
fn an_upload_ends_with_its_connection() {
    for ends in [false, true] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let peer = thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            stream.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
            let mut out = Vec::new();
            h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
            stream.write_all(&out).unwrap();
            let mut taken = 0;
            while taken < 65535 {
                let next = Frame::read(&mut stream).unwrap();
                if next.kind == h2::DATA {
                    taken += next.payload.len();
                }
            }
            let status: &[u8] = if ends { b"200" } else { b"100" };
            let (mut block, mut out) = (Vec::new(), Vec::new());
            hpack::encode(&mut block, b":status", status);
            h2::headers(&mut out, 1, &block, ends);
            stream.write_all(&out).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        });
        let done = upload("lost", &[7; 1 << 20], &url);
        // The reply is there, but the server did not take all of the body.
        assert_eq!(done.status.code(), Some(18), "{done:?}");
        peer.join().unwrap();
    }
}

/// The requests of many transfers are more than what waits for a server that
/// does not read yet.
#[test]
fn a_slow_server_gets_every_request() {
    const COUNT: usize = 100;
    let (url, peer) = serve(|mut stream| {
        thread::sleep(std::time::Duration::from_millis(500));
        let mut seen = 1;
        while seen < COUNT {
            seen += usize::from(Frame::read(&mut stream).unwrap().kind == h2::HEADERS);
        }
        let (mut block, mut out) = (Vec::new(), Vec::new());
        hpack::encode(&mut block, b":status", b"200");
        for at in 0..COUNT as u32 {
            h2::headers(&mut out, 2 * at + 1, &block, true);
        }
        stream.write_all(&out).unwrap();
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let path = std::env::temp_dir().join(format!("curl-fields-{}", std::process::id()));
    std::fs::write(&path, format!("X-Long: {}", "a".repeat(100_000))).unwrap();
    let fields = format!("@{}", path.display());
    let urls = format!("{url}[1-{COUNT}]");
    let own = ["-Z", "--parallel-max", "100", "--http2-prior-knowledge"];
    let show = ["-H", &fields, "-w", "%{exitcode} ", &urls];
    let done = curl(&[&own[..], &show].concat());
    std::fs::remove_file(&path).unwrap();
    let text = String::from_utf8(done.stdout).unwrap();
    assert_eq!(text, "0 ".repeat(COUNT));
    peer.join().unwrap();
}

/// The server ends its reply, and takes the rest of the body a while later.
#[test]
fn a_reply_does_not_end_an_upload() {
    let (url, peer) = serve(move |mut stream| {
        header(&mut stream);
        let mut out = Vec::new();
        h2::frame(&mut out, h2::DATA, h2::END, 1, b"early");
        stream.write_all(&out).unwrap();
        thread::sleep(Duration::from_secs(6));
        let mut count = 0;
        loop {
            let next = Frame::read(&mut stream).unwrap();
            if next.kind == h2::DATA {
                count += next.payload.len();
                if next.flags & h2::END != 0 {
                    break;
                }
            }
        }
        assert_eq!(count, LARGE);
    });
    let done = upload("early", &vec![7; LARGE], &url);
    peer.join().unwrap();
    assert_eq!(done.stdout, b"early", "{done:?}");
    assert_eq!(done.status.code(), Some(0));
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

/// The same through a tunnel whose proxy gives no more room than what a stream begins with. So the
/// reply arrives while the body waits.
#[test]
fn an_early_refusal_comes_through_a_full_tunnel() {
    const ROOM: usize = 65535;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let proxy = format!("https://{}", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut site = bu_tls::fixture::Site::default();
        site.protocols = &[b"h2"];
        let mut stream = bu_tls::fixture::accept(listener.accept().unwrap().0, &site).unwrap();
        stream.read_exact(&mut [0; h2::PREFACE.len()]).unwrap();
        let (mut block, mut out) = (Vec::new(), Vec::new());
        h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
        hpack::encode(&mut block, b":status", b"200");
        h2::headers(&mut out, 1, &block, false);
        stream.write_all(&out).unwrap();
        let mut count = 0;
        while count < ROOM {
            let next = Frame::read(&mut stream).unwrap();
            if next.kind == h2::DATA {
                count += next.payload.len();
            }
        }
        let mut out = Vec::new();
        let reply = b"HTTP/1.1 413 Large\r\nContent-Length: 4\r\n\r\nbig\n";
        h2::frame(&mut out, h2::DATA, 0, 1, reply);
        stream.write_all(&out).unwrap();
        let _ = stream.read_to_end(&mut Vec::new());
        count
    });
    let path = std::env::temp_dir().join(format!("curl-full-{}", std::process::id()));
    std::fs::write(&path, vec![b'x'; 4 * ROOM]).unwrap();
    let head = ["--proxy-insecure", "--proxy-http2", "-p", "-x", &proxy];
    let rest = [
        "-H",
        "Expect:",
        "-T",
        path.to_str().unwrap(),
        "http://h.test/",
    ];
    let done = curl(&[&head[..], &rest].concat());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(done.stdout, b"big\n", "{done:?}");
    assert_eq!(done.status.code(), Some(0));
    assert_eq!(peer.join().unwrap(), ROOM);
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

/// What a server of HTTP/2 does with the requests of its connections.
#[derive(Clone, Copy)]
struct Manners {
    /// The most streams at a time.
    streams: u8,
    /// It answers once this many requests are there, on all connections.
    crowd: usize,
    /// It resets this stream with INTERNAL_ERROR.
    fails: u32,
    /// It leaves after this stream of the first connection, and has not looked
    /// at the later ones.
    last: u32,
}
/// Serve one connection after another, all at the same time. The number of them
/// is there once curl is done.
fn crowd(manners: Manners) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let all = Arc::new(Barrier::new(manners.crowd));
    thread::spawn(move || loop {
        let mut stream = listener.accept().unwrap().0;
        let first = seen.fetch_add(1, Relaxed) == 0;
        let all = all.clone();
        thread::spawn(move || {
            if stream.read_exact(&mut [0; h2::PREFACE.len()]).is_err() {
                return;
            }
            let mut out = Vec::new();
            h2::frame(
                &mut out,
                h2::SETTINGS,
                0,
                0,
                &[0, 3, 0, 0, 0, manners.streams],
            );
            stream.write_all(&out).unwrap();
            while let Ok(next) = Frame::read(&mut stream) {
                if next.kind != h2::HEADERS {
                    continue;
                }
                let id = next.stream;
                if first && id > manners.last {
                    let mut out = Vec::new();
                    const GOAWAY: u8 = 7;
                    let last = [0, 0, 0, manners.last as u8, 0, 0, 0, 0];
                    h2::frame(&mut out, GOAWAY, 0, 0, &last);
                    stream.write_all(&out).unwrap();
                    continue;
                }
                let (all, mut stream) = (all.clone(), stream.try_clone().unwrap());
                thread::spawn(move || {
                    all.wait();
                    let (mut block, mut out) = (Vec::new(), Vec::new());
                    hpack::encode(&mut block, b":status", b"200");
                    if id == manners.fails {
                        h2::frame(&mut out, h2::RST_STREAM, 0, id, &[0, 0, 0, 2]);
                    } else {
                        h2::headers(&mut out, id, &block, false);
                        h2::frame(&mut out, h2::DATA, h2::END, id, b"ok\n");
                    }
                    stream.write_all(&out).unwrap();
                });
            }
        });
    });
    (url, count)
}
/// Make these transfers at the same time. The result is the number of the
/// connections, and the sorted statuses of the transfers.
fn together(manners: Manners, transfers: usize, more: &[&str]) -> (usize, String) {
    let (url, count) = crowd(manners);
    let urls = format!("{url}[1-{transfers}]");
    let own = ["-Z", "--http2-prior-knowledge", "-o", "/dev/null"];
    let show = ["-w", "%{exitcode}\\n", &urls];
    let done = curl(&[&own[..], more, &show].concat());
    let text = String::from_utf8(done.stdout).unwrap();
    let mut codes: Vec<_> = text.lines().collect();
    codes.sort();
    (count.load(Relaxed), codes.join(" "))
}
const EASY: Manners = Manners {
    streams: 100,
    crowd: 5,
    fails: 0,
    last: 1000,
};

/// None of the replies comes before all the requests are there, so the streams
/// are open at the same time.
#[test]
fn transfers_at_the_same_time_share_a_connection() {
    let good = "0 0 0 0 0".to_string();
    assert_eq!(together(EASY, 5, &[]), (1, good.clone()));
    // The first five have to end before the others can start.
    let most = together(EASY, 10, &["--parallel-max", "5"]);
    assert_eq!(most, (1, format!("{good} {good}")));
    let hurries = together(EASY, 5, &["--parallel-immediate"]);
    assert_eq!(hurries, (5, good));
}

/// The original sends no request of that size, and here it would end the
/// connection for the transfer beside it.
#[test]
fn a_request_that_is_too_large_fails_alone() {
    let (url, _) = crowd(Manners { crowd: 1, ..EASY });
    let path = std::env::temp_dir().join(format!("curl-huge-{}", std::process::id()));
    let row = format!("X-Long: {}\n", "a".repeat(100_000));
    std::fs::write(&path, row.repeat(25)).unwrap();
    let fields = format!("@{}", path.display());
    let own = ["--http2-prior-knowledge", "-w", "%{exitcode}\\n", "-o"];
    let own = [&own[..], &["/dev/null", &url]].concat();
    let next = ["--next", "-sS", "-m", "10", "-H", &fields];
    let done = curl(&[&["-Z"], &own[..], &next, &own].concat());
    std::fs::remove_file(&path).unwrap();
    let text = String::from_utf8(done.stdout).unwrap();
    let mut codes: Vec<_> = text.lines().collect();
    codes.sort();
    assert_eq!(codes, ["0", "100"], "{:?}", done.stderr);
}

/// Another connection takes what is more than the server allows on one.
#[test]
fn a_server_limits_the_transfers_on_a_connection() {
    let few = Manners { streams: 2, ..EASY };
    assert_eq!(together(few, 5, &[]), (3, "0 0 0 0 0".into()));
}

#[test]
fn a_transfer_fails_alone() {
    let fails = Manners { fails: 3, ..EASY };
    assert_eq!(together(fails, 5, &[]), (1, "0 0 0 0 92".into()));
}

/// What a server that leaves did not look at goes to another connection.
#[test]
fn a_goodbye_moves_the_later_transfers() {
    let leaves = Manners { last: 3, ..EASY };
    assert_eq!(together(leaves, 5, &[]), (2, "0 0 0 0 0".into()));
}

/// Over HTTP/2, that leaves the connection as it is.
#[test]
fn a_refusal_leaves_its_connection() {
    let (url, peer) = serve(|mut stream| {
        for id in [1, 3] {
            if id > 1 {
                while Frame::read(&mut stream).unwrap().kind != h2::HEADERS {}
            }
            let (mut block, mut out) = (Vec::new(), Vec::new());
            hpack::encode(&mut block, b":status", b"413");
            h2::headers(&mut out, id, &block, true);
            stream.write_all(&out).unwrap();
        }
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let show = ["-w", "%{http_code} %{num_connects} %{size_upload}\\n"];
    let path = std::env::temp_dir().join(format!("curl-large-{}", std::process::id()));
    std::fs::write(&path, vec![7; LARGE]).unwrap();
    let own = ["--http2-prior-knowledge", "-T", path.to_str().unwrap()];
    let next = ["--next", "-sS", "-m", "10", "--http2-prior-knowledge"];
    let done = curl(&[&own[..], &show, &[&url], &next, &show, &[&url]].concat());
    std::fs::remove_file(&path).unwrap();
    let text = String::from_utf8(done.stdout).unwrap();
    let rows: Vec<Vec<&str>> = text.lines().map(|row| row.split(' ').collect()).collect();
    assert_eq!(rows[0][..2], ["413", "1"], "{text}");
    assert!(rows[0][2].parse::<usize>().unwrap() < LARGE, "{text}");
    assert_eq!(rows[1], ["413", "0", "0"], "{text}");
    peer.join().unwrap();
}

/// The way of a server over QUIC to its first client.
struct Line(std::net::UdpSocket, Option<std::net::SocketAddr>);
impl bu_quic::Wire for Line {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        let client = self.1.ok_or(io::ErrorKind::NotConnected)?;
        self.0.send_to(datagram, client).map(|_| ())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        let wait = wait.clamp(Duration::from_millis(1), Duration::from_secs(20));
        self.0.set_read_timeout(Some(wait))?;
        match self.0.recv_from(buffer) {
            Ok((count, from)) => {
                self.1 = Some(from);
                Ok(Some(count))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}
/// A server for one upload: its URL, the options for it, the body that came,
/// and word of the first part of it.
fn taker(
    version: u8,
) -> (
    String,
    &'static [&'static str],
    JoinHandle<Vec<u8>>,
    Receiver<()>,
) {
    let (told, first) = std::sync::mpsc::channel();
    // Take parts until there are no more, and tell of the first one.
    let gather = move |next: &mut dyn FnMut() -> Option<Vec<u8>>| {
        let mut body = Vec::new();
        while let Some(part) = next() {
            body.extend(part);
            if body.windows(3).any(|own| own == b"one") {
                let _ = told.send(());
            }
        }
        body
    };
    if version == 3 {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("https://{}/", socket.local_addr().unwrap());
        let peer = thread::spawn(move || {
            let mut site = bu_tls::fixture::Site::default();
            site.protocols = &[bu_http3::NAME];
            let greeting = bu_quic::server::Greeting::Accept;
            let mut server = Server::accept(Line(socket, None), &site, greeting).unwrap();
            server.settle(&[]);
            let id = server.start().unwrap();
            let body = gather(&mut || loop {
                let mut part = Vec::new();
                let read = server.end.connection.read(id, &mut part);
                if !part.is_empty() {
                    return Some(part);
                }
                if read == bu_quic::Read::End {
                    return None;
                }
                server.end.pump(Duration::from_secs(1)).unwrap();
            });
            server.header(id, &[(":status", "200")]);
            server.body(id, b"ok\n").unwrap();
            server.finish(id);
            server.linger();
            body
        });
        return (url, &["-k", "--http3-only"], peer, first);
    }
    if version == 2 {
        let (send, body) = std::sync::mpsc::channel();
        let (url, peer) = serve(move |mut stream| {
            let mut ended = false;
            let body = gather(&mut || loop {
                if ended {
                    return None;
                }
                let next = Frame::read(&mut stream).unwrap();
                if next.kind == h2::DATA {
                    ended = next.flags & h2::END != 0;
                    return Some(next.payload);
                }
            });
            header(&mut stream);
            let mut out = Vec::new();
            h2::frame(&mut out, h2::DATA, h2::END, 1, b"ok\n");
            stream.write_all(&out).unwrap();
            send.send(body).unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        });
        let peer = thread::spawn(move || {
            peer.join().unwrap();
            body.recv().unwrap()
        });
        return (url, &["--http2-prior-knowledge"], peer, first);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut stream = BufReader::new(listener.accept().unwrap().0);
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            stream.read_line(&mut line).unwrap();
        }
        let body = gather(&mut || {
            let mut size = String::new();
            stream.read_line(&mut size).unwrap();
            let size = usize::from_str_radix(size.trim_end(), 16).unwrap();
            let mut part = vec![0; size + 2];
            stream.read_exact(&mut part).unwrap();
            part.truncate(size);
            (size > 0).then_some(part)
        });
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n";
        stream.get_mut().write_all(reply).unwrap();
        body
    });
    (url, &["-H", "Expect:"], peer, first)
}

/// SSLKEYLOGFILE gets the secrets of both kinds of connections, over TCP and QUIC.
#[test]
fn the_secrets_of_a_connection_go_to_a_file() {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("curl-secrets-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let secrets = |url: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_curl"))
            .args(["-q", "-sSk", "-m", "10", "-d", "one", url])
            .args(args)
            .env("SSLKEYLOGFILE", &path)
            .output()
            .unwrap();
        assert_eq!(out.stdout, b"ok\n", "{out:?}");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let lines = text.lines().map(|line| line.split(' ').collect::<Vec<_>>());
        let lines = lines.map(|words| {
            assert_eq!((words.len(), words[1].len()), (3, 64), "{text}");
            words[0].to_owned()
        });
        lines.collect::<Vec<_>>()
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        for _ in 0..2 {
            let stream = listener.accept().unwrap().0;
            let site = bu_tls::fixture::Site::default();
            answer(bu_tls::fixture::accept(stream, &site).unwrap());
        }
    });
    let modern = [
        "CLIENT_HANDSHAKE_TRAFFIC_SECRET",
        "SERVER_HANDSHAKE_TRAFFIC_SECRET",
        "EXPORTER_SECRET",
        "CLIENT_TRAFFIC_SECRET_0",
        "SERVER_TRAFFIC_SECRET_0",
    ];
    assert_eq!(secrets(&url, &[]), modern);
    assert_eq!(secrets(&url, &["--tls-max", "1.2"]), ["CLIENT_RANDOM"]);
    peer.join().unwrap();
    let (url, args, peer, _first) = taker(3);
    assert_eq!(secrets(&url, args), modern);
    peer.join().unwrap();
}

/// A connection to a proxy with an old version of TLS is only for transfers that ask for it.
#[test]
fn an_old_version_to_a_proxy_is_not_for_the_next_transfer() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let proxy = format!("https://{}", listener.local_addr().unwrap());
    let peer = thread::spawn(move || {
        let mut site = bu_tls::fixture::Site::default();
        site.newest = bu_tls::Version::Tls10;
        let accept = || bu_tls::fixture::accept(listener.accept().unwrap().0, &site);
        // It stays open, so the next transfer could use it.
        let mut first = accept().unwrap();
        answer(&mut first);
        assert!(accept().is_err());
    });
    let own = ["--proxy-insecure", "-x", &proxy, "--proxy-ciphers"];
    let own = [&own[..], &["DEFAULT:@SECLEVEL=0", "http://h.test/"]].concat();
    let next = ["--next", "-sS", "-m", "10"];
    let done = curl(&[&["--proxy-tlsv1"], &own[..], &next, &own].concat());
    assert_eq!(done.stdout, b"ok\n", "{done:?}");
    assert_eq!(done.status.code(), Some(35), "{done:?}");
    peer.join().unwrap();
}

/// A mail server that tells of the first part of a mail, and gives all of it.
fn mailbox() -> (String, JoinHandle<Vec<u8>>, Receiver<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("smtp://{}/own", listener.local_addr().unwrap());
    let (told, first) = std::sync::mpsc::channel();
    let peer = thread::spawn(move || {
        let mut stream = BufReader::new(listener.accept().unwrap().0);
        stream.get_mut().write_all(b"220 own\r\n").unwrap();
        let mut line = Vec::new();
        while !line.starts_with(b"DATA") {
            line.clear();
            stream.read_until(b'\n', &mut line).unwrap();
            let reply = if line.starts_with(b"DATA") { 354 } else { 250 };
            let reply = format!("{reply} own\r\n");
            stream.get_mut().write_all(reply.as_bytes()).unwrap();
        }
        let mut mail = Vec::new();
        while !mail.ends_with(b"\r\n.\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            mail.push(byte[0]);
            if mail == b"one" {
                told.send(()).unwrap();
            }
        }
        stream.get_mut().write_all(b"250 own\r\n").unwrap();
        mail
    });
    (url, peer, first)
}
/// The second part of a mail begins with a dot that ends no line of its own.
#[test]
fn a_mail_goes_out_as_it_comes() {
    let (url, peer, first) = mailbox();
    let mut child = Command::new(env!("CARGO_BIN_EXE_curl"))
        .args(["-q", "-sS", "-m", "20", "-T", "-", "--mail-from", "a@b"])
        .args(["--mail-rcpt", "c@d", &url])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"one").unwrap();
    assert!(first.recv_timeout(Duration::from_secs(10)).is_ok());
    input.write_all(b"\r\n").unwrap();
    thread::sleep(Duration::from_millis(100));
    input.write_all(b".two").unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(peer.join().unwrap(), b"one\r\n..two\r\n.\r\n");
}

/// The second part is there only once the server has the first.
#[test]
fn an_upload_goes_out_as_it_comes() {
    for version in 1..=3 {
        let (url, own, peer, first) = taker(version);
        let mut child = Command::new(env!("CARGO_BIN_EXE_curl"))
            .args(["-q", "-sS", "-m", "20", "-T", "-", &url])
            .args(own)
            .env_remove("http_proxy")
            .env_remove("all_proxy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"one").unwrap();
        let came = first.recv_timeout(Duration::from_secs(10));
        assert!(came.is_ok(), "HTTP/{version}");
        input.write_all(&vec![b'x'; 1 << 20]).unwrap();
        drop(input);
        let done = child.wait_with_output().unwrap();
        assert_eq!(done.status.code(), Some(0), "HTTP/{version}: {done:?}");
        assert_eq!(done.stdout, b"ok\n");
        let body = peer.join().unwrap();
        let count = body.iter().filter(|&&b| b == b'x').count();
        assert!(count >= 1 << 20 && body.windows(3).any(|own| own == b"one"));
    }
}
