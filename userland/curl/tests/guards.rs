//! What must not happen, whatever a server does: a file that loses what it
//! holds, a transfer that takes more bytes or time than it may, and a secret
//! that reaches another server. The reference's own behavior is the measure,
//! apart from the files that it empties.
use bu_tls::fixture;
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("curl-guard-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_curl"));
        command.env_clear().current_dir(&self.0);
        command.args(["-q", "-sS", "-m", "8"]).args(args);
        command
    }
    fn curl(&self, args: &[&str]) -> Output {
        let mut command = self.command(args);
        command.stdin(Stdio::null()).output().unwrap()
    }
    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), text).unwrap();
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap_or_else(|_| b"(absent)".to_vec())
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Give each connection to `talk`. A client can leave at any time.
fn listen(talk: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let talk = Arc::new(talk);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let talk = talk.clone();
            thread::spawn(move || talk(stream.unwrap()));
        }
    });
    port
}
fn head(input: &mut impl BufRead) -> String {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if input.read_line(&mut head).unwrap_or(0) == 0 {
            return String::new();
        }
    }
    head
}
/// An HTTP server whose connections stay open after each answer. An answer that
/// does not end with a line for the client ends the connection.
type Log = Arc<Mutex<Vec<String>>>;
fn site(answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> (String, Log) {
    let log = Log::default();
    let seen = log.clone();
    let port = listen(move |stream| {
        let mut input = BufReader::new(&stream);
        loop {
            let head = head(&mut input);
            if head.is_empty() {
                return;
            }
            let answer = answer(&head);
            seen.lock().unwrap().push(head);
            if (&stream).write_all(&answer).is_err() || answer.ends_with(CUT) {
                return;
            }
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}
/// The end of an answer that is shorter than it says.
const CUT: &[u8] = b"cut";
fn reply(status: &str, fields: &str, body: &str) -> Vec<u8> {
    let length = body.len();
    format!("HTTP/1.1 {status}\r\n{fields}Content-Length: {length}\r\n\r\n{body}").into()
}

#[test]
fn a_local_file_survives_its_own_url() {
    let dir = Dir::new("own");
    let data: Vec<u8> = (0..200_000).map(|n| (n / 7) as u8).collect();
    dir.write("archive", &data);
    let url = format!("file://{}/archive", dir.0.display());
    fs::hard_link(dir.0.join("archive"), dir.0.join("other")).unwrap();
    for args in [&["-O"][..], &["-o", "other"], &["-I", "-o", "archive"]] {
        let out = dir.curl(&[args, &[&url]].concat());
        assert_eq!(out.status.code(), Some(23), "{args:?}");
        assert!(dir.read("archive") == data, "{args:?}");
    }
    // The source is older than the copy.
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let source = fs::File::options().append(true).open(dir.0.join("archive"));
    source.unwrap().set_modified(old).unwrap();
    for args in [&[][..], &["-i"], &["-I"]] {
        dir.write("cached", "cached");
        let common = ["-z", "cached", "-o", "cached", &url];
        assert_eq!(dir.curl(&[args, &common].concat()).status.code(), Some(0));
        assert_eq!(dir.read("cached"), b"cached", "{args:?}");
    }
}

#[test]
fn a_tag_is_kept_only_for_a_whole_body() {
    let dir = Dir::new("tag");
    let (url, log) = site(|head| {
        if head.contains("If-None-Match: \"new\"") {
            return reply("304 Not Modified", "ETag: \"new\"\r\n", "");
        }
        let status = if head.contains(" /none ") {
            return reply("404 Not Found", "ETag: \"none\"\r\n", "none");
        } else {
            "HTTP/1.1 200 OK\r\nETag: \"new\"\r\nContent-Length: 10\r\n\r\ncut"
        };
        status.into()
    });
    dir.write("tag", "\"old\"\n");
    let tags = ["--etag-compare", "tag", "--etag-save", "tag"];
    let again = ["--retry", "1", "--retry-all-errors", "-o", "cached"];
    let out = dir.curl(&[&tags[..], &again, &[&url]].concat());
    assert_eq!(out.status.code(), Some(18), "{out:?}");
    assert_eq!(dir.read("tag"), b"\"old\"\n");
    for head in log.lock().unwrap().iter() {
        assert!(head.contains("If-None-Match: \"old\""), "{head}");
    }
    let none = format!("{url}/none");
    assert!(dir.curl(&[&tags[..], &[&none]].concat()).status.success());
    assert_eq!(dir.read("tag"), b"\"old\"\n");
}

#[test]
fn a_file_that_is_complete_stays_as_it_is() {
    let dir = Dir::new("complete");
    let (url, _) = site(|head| {
        assert!(head.contains("Range: bytes=4-"), "{head}");
        match head.split(' ').nth(1).unwrap_or_default() {
            "/same" => reply("200 OK", "", "same"),
            "/more" => reply("200 OK", "", "more1"),
            "/end" => reply("416 No", "", "x"),
            _ => reply("416 No", "Content-Range: bytes */5\r\n", "x"),
        }
    });
    for (path, args, status) in [
        ("/same", &[][..], 0),
        ("/same", &["-f"], 0),
        ("/more", &[], 33),
        ("/end", &[], 0),
        ("/end", &["-f"], 0),
        ("/other", &[], 33),
        ("/other", &["-f"], 22),
    ] {
        dir.write("part", "1234");
        let url = format!("{url}{path}");
        let out = dir.curl(&[args, &["-C", "-", "-o", "part", &url]].concat());
        assert_eq!(out.status.code(), Some(status), "{path} {args:?}");
        assert_eq!(dir.read("part"), b"1234", "{path} {args:?}");
    }
}

#[test]
fn a_resumed_file_that_changes_gets_no_more() {
    let dir = Dir::new("resume");
    for whole in [false, true] {
        let part = dir.0.join("part");
        let gone = part.clone();
        let (url, _) = site(move |_| {
            fs::remove_file(&gone).unwrap();
            let fields = "Content-Range: bytes 4-7/8\r\n";
            if whole {
                return reply("416 No", "Content-Range: bytes */4\r\n", "");
            }
            reply("206 Partial Content", fields, "5678")
        });
        dir.write("part", "1234");
        let out = dir.curl(&["-C", "-", "-o", "part", &url]);
        assert_eq!(out.status.code(), Some(23), "{out:?}");
        assert!(!part.exists());
    }
}

/// Send the parts of a first answer to a request that waits to send its body.
fn upload(dir: &Dir, parts: &'static [&'static [u8]]) -> (Output, usize) {
    let taken = Arc::new(Mutex::new(0));
    let count = taken.clone();
    let port = listen(move |stream| {
        let mut input = BufReader::new(&stream);
        head(&mut input);
        for part in parts {
            if (&stream).write_all(part).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut body = vec![0; LARGE];
        if input.read_exact(&mut body).is_ok() {
            *count.lock().unwrap() = body.len();
            let _ = (&stream).write_all(&reply("200 OK", "", "ok"));
        }
    });
    dir.write("large", vec![7; LARGE]);
    let out = dir.curl(&["-T", "large", &format!("http://127.0.0.1:{port}/x")]);
    let taken = *taken.lock().unwrap();
    (out, taken)
}
const LARGE: usize = 2 << 20;

#[test]
fn an_interim_reply_can_come_in_parts() {
    let dir = Dir::new("interim");
    let whole: [&'static [&'static [u8]]; 3] = [
        &[b"HTTP/1.1", b" 100 Continue\r\n\r\n"],
        &[b"H", b"TTP/1.1 100 Continue\r\nX: y\r\n", b"\r\n"],
        // The rest never comes, so the body goes after a second.
        &[b"HTTP/1.1"],
    ];
    for parts in whole {
        let (out, taken) = upload(&dir, parts);
        assert_eq!(taken, LARGE, "{parts:?} {out:?}");
    }
    // A final reply in parts still keeps the body back.
    let (out, taken) = upload(
        &dir,
        &[b"HTTP/1.1 4", b"13 No\r\nContent-Length: 2\r\n\r\nno"],
    );
    assert_eq!((&out.stdout[..], taken), (&b"no"[..], 0), "{out:?}");
}

#[test]
fn an_endless_interim_reply_ends() {
    let dir = Dir::new("endless");
    dir.write("large", vec![7; LARGE]);
    for (start, piece) in [
        ("HTTP/1.1 100 ", "yyyyyyyyyyyyyyyy"),
        ("HTTP/1.1 100 C\r\n", "A: yyyyyyyyyyy\r\n"),
    ] {
        let port = listen(move |stream| {
            head(&mut BufReader::new(&stream));
            let piece = piece.repeat(4096);
            let _ = (&stream).write_all(start.as_bytes());
            while (&stream).write_all(piece.as_bytes()).is_ok() {}
        });
        let out = dir.curl(&["-T", "large", &format!("http://127.0.0.1:{port}/x")]);
        assert_eq!(out.status.code(), Some(100), "{out:?}");
    }
}

/// An FTP server with one file, which also stands for any listing.
fn ftp(data: &'static [u8], sized: bool) -> String {
    storing(data, sized).0
}
/// The same, with what it stores.
fn storing(data: &'static [u8], sized: bool) -> (String, Log) {
    let log = Log::default();
    let stored = log.clone();
    let port = listen(move |stream| {
        let mut out = &stream;
        let mut data_port = None;
        let mut start = 0;
        out.write_all(b"220 ready\r\n").unwrap();
        for line in BufReader::new(&stream).lines() {
            let Ok(line) = line else { return };
            let (verb, arg) = line.split_once(' ').unwrap_or((&line, ""));
            let answer = match verb {
                "USER" => "230 in".into(),
                "PWD" => "257 \"/\"".into(),
                "EPSV" => {
                    let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                    let port = own.local_addr().unwrap().port();
                    data_port = Some(own);
                    format!("229 go (|||{port}|)")
                }
                "SIZE" if sized => format!("213 {}", data.len()),
                "SIZE" => "500 unknown".into(),
                "REST" => {
                    start = arg.parse().unwrap();
                    "350 more".into()
                }
                "RETR" | "LIST" => {
                    let mut to = data_port.take().unwrap().accept().unwrap().0;
                    let _ = out.write_all(b"150 go\r\n");
                    let _ = to.write_all(&data[start..]);
                    "226 done".into()
                }
                "STOR" | "APPE" => {
                    let mut from = data_port.take().unwrap().accept().unwrap().0;
                    let _ = out.write_all(b"150 go\r\n");
                    let mut text = format!("{verb} ");
                    from.read_to_string(&mut text).unwrap();
                    stored.lock().unwrap().push(text);
                    "226 done".into()
                }
                _ => "200 fine".to_owned(),
            };
            if out.write_all(format!("{answer}\r\n").as_bytes()).is_err() {
                return;
            }
        }
    });
    (format!("ftp://127.0.0.1:{port}"), log)
}

/// Several transfers share one session. A server can end it at any time, and as
/// it does so without an answer to the first command of a transfer, a new one
/// takes over. The original gives up there with 56, or with 28 after a 421.
#[test]
fn a_session_that_ends_between_transfers_is_replaced() {
    for goodbye in ["", "421 gone\r\n"] {
        let sessions = Log::default();
        let seen = sessions.clone();
        let port = listen(move |stream| {
            let mut out = &stream;
            let mut data = None;
            let mut sent = false;
            let first = seen.lock().unwrap().is_empty();
            seen.lock().unwrap().push(String::new());
            out.write_all(b"220 ready\r\n").unwrap();
            for line in BufReader::new(&stream).lines() {
                let Ok(line) = line else { return };
                let answer = match line.split(' ').next().unwrap() {
                    // Only now does it go, so no look at the connection tells.
                    "EPSV" if first && sent => {
                        let _ = out.write_all(goodbye.as_bytes());
                        return;
                    }
                    "USER" => "230 in".into(),
                    "PWD" => "257 \"/\"".into(),
                    "SIZE" => "213 5".into(),
                    "EPSV" => {
                        let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                        let port = own.local_addr().unwrap().port();
                        data = Some(own);
                        format!("229 go (|||{port}|)")
                    }
                    "RETR" => {
                        let mut to = data.take().unwrap().accept().unwrap().0;
                        out.write_all(b"150 go\r\n").unwrap();
                        to.write_all(b"text\n").unwrap();
                        sent = true;
                        "226 done".into()
                    }
                    _ => "200 fine".to_owned(),
                };
                if out.write_all(format!("{answer}\r\n").as_bytes()).is_err() {
                    return;
                }
            }
        });
        let dir = Dir::new("again");
        let url = |name: &str| format!("ftp://127.0.0.1:{port}/{name}");
        let out = dir.curl(&[&url("a"), &url("b"), &url("c")]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(out.stdout, b"text\ntext\ntext\n");
        assert_eq!(sessions.lock().unwrap().len(), 2);
    }
}

/// A server that ends the connection after an interim reply has still said that
/// much. The expected output is that of the original.
#[test]
fn interim_replies_count_when_nothing_follows() {
    let dir = Dir::new("hints");
    let (url, _) = site(|head| match head.contains(" /hints ") {
        true => b"HTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\nHTTP/1.1 cut".to_vec(),
        false => b"HTTP/1.1 100 Continue\r\n\r\ngarbage\r\n\r\ncut".to_vec(),
    });
    let format = "[%{http_code} %{exitcode} %{size_header} %{num_headers} %{http_version}]";
    for (path, text) in [
        (
            "/hints",
            "HTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\n[103 52 37 1 1.1]",
        ),
        ("/garbage", "HTTP/1.1 100 Continue\r\n\r\n[100 8 25 0 1.1]"),
    ] {
        let out = dir.curl(&["-i", "-w", format, &(url.clone() + path)]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), text);
    }
}

/// The size of a text at a server can count each end of a line as one byte or
/// as two. The original takes it for a place in the local file, and leaves out
/// what is between the two. A file that is not the start of this one, or longer,
/// keeps all that it has, and gets no less than from the original.
#[test]
fn a_text_that_goes_on_has_all_its_lines() {
    let dir = Dir::new("text");
    dir.write("text", "A\nBC");
    for (there, args, want) in [
        (&b""[..], &[][..], Some("STOR A\r\nBC")),
        (b"A", &[], Some("APPE \r\nBC")),
        (b"A\r\n", &[], Some("APPE BC")),
        (b"A\r\n", &["-a"], Some("APPE BC")),
        (b"A\r\nB", &[], Some("APPE C")),
        (b"A\r\nBC", &[], None),
        (b"A\r\nBCD", &[], None),
        (b"A\n", &[], Some("APPE BC")),
        (b"A\nB", &[], Some("APPE C")),
        (b"A\nBC", &[], None),
        (b"12", &[], Some("APPE BC")),
        (b"123", &[], Some("APPE C")),
        (b"1234", &[], None),
        (b"12345", &[], None),
    ] {
        let (url, log) = storing(there, true);
        let url = url + "/f";
        let own = ["-B", "-C", "-", "-T", "text", &url];
        let out = dir.curl(&[args, &own].concat());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let log = log.lock().unwrap();
        assert_eq!(log.first().map(String::as_str), want, "{there:?}");
    }
}
/// A TFTP server whose file never ends.
fn endless_tftp() -> String {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("tftp://{}/f", socket.local_addr().unwrap());
    thread::spawn(move || {
        let mut buf = [0; 600];
        loop {
            let (_, client) = socket.recv_from(&mut buf).unwrap();
            let own = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            own.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut block = 1u16;
            loop {
                let packet = [&[0, 3][..], &block.to_be_bytes(), &[7; 512]].concat();
                let _ = own.send_to(&packet, client);
                if own.recv_from(&mut buf).is_err() {
                    break;
                }
                block = block.wrapping_add(1);
            }
        }
    });
    url
}

#[test]
fn no_protocol_gets_past_the_largest_size() {
    let dir = Dir::new("largest");
    let (url, _) = site(|_| {
        let chunk = format!("3e8\r\n{}\r\n", "x".repeat(1000)).repeat(50);
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunk}0\r\n\r\n").into()
    });
    const DATA: &[u8] = &[b'\n'; 50_000];
    let file = |url: String| url + "/f";
    dir.write("source", DATA);
    for args in [
        &[&url[..]][..],
        &["--raw", &url],
        &[&file(ftp(DATA, false))],
        &["-B", &file(ftp(DATA, true))],
        &[&(ftp(DATA, true) + "/")],
        &[&endless_tftp()],
        &[&format!("file://{}/source", dir.0.display())],
    ] {
        let out = dir.curl(&[&["--max-filesize", "2000", "-o", "f"], args].concat());
        assert_eq!(out.status.code(), Some(63), "{args:?} {out:?}");
        assert_eq!(dir.read("f").len(), 2000, "{args:?}");
    }
}

#[test]
fn the_time_limit_ends_tftp() {
    let dir = Dir::new("tftp");
    let start = Instant::now();
    let out = dir.curl(&["-m", "1", "-o", "f", &endless_tftp()]);
    assert_eq!(out.status.code(), Some(28), "{out:?}");
    // A server that says nothing.
    let silent = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("tftp://{}/f", silent.local_addr().unwrap());
    dir.write("up", "up");
    for args in [&[][..], &["-T", "up"]] {
        let out = dir.curl(&[&["-m", "1", &url], args].concat());
        assert_eq!(out.status.code(), Some(28), "{out:?}");
    }
    assert!(start.elapsed() < Duration::from_secs(7));
}

#[test]
fn a_reply_without_a_body_ends_at_once() {
    let dir = Dir::new("bodyless");
    let (url, _) = site(|head| {
        let status = if head.contains("/304") { 304 } else { 204 };
        format!("HTTP/1.1 {status} X\r\nContent-Length: 5\r\n\r\n").into()
    });
    for path in ["/204", "/304"] {
        let out = dir.curl(&["--ignore-content-length", &format!("{url}{path}")]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
}

/// As curl 8.24.0 has it. 8.14.1 ends with status 18 after the whole file.
#[test]
fn an_ftp_range_can_reach_past_the_end() {
    let dir = Dir::new("range");
    for sized in [true, false] {
        for (range, size) in [("0-999", 500), ("100-999", 400), ("0-99", 100)] {
            let url = ftp(&[b'x'; 500], sized) + "/f";
            let out = dir.curl(&["-r", range, &url]);
            assert_eq!(out.status.code(), Some(0), "{range} {out:?}");
            assert_eq!(out.stdout.len(), size, "{range}");
        }
    }
    let out = dir.curl(&["-r", "600-999", &(ftp(&[b'x'; 500], true) + "/f")]);
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "curl: (36) Offset (600) was beyond file size (500)\n"
    );
}

/// As curl 8.24.0 has it. 8.14.1 gives 42, the status of the other transfer.
#[test]
fn the_first_failure_of_many_counts() {
    let dir = Dir::new("overtaken");
    let port = listen(|stream| {
        let mut input = BufReader::new(&stream);
        if head(&mut input).contains("/none") {
            thread::sleep(Duration::from_millis(300));
            let _ = (&stream).write_all(&reply("404 Not Found", "", ""));
            return;
        }
        let _ = (&stream).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n");
        for _ in 0..100 {
            if (&stream).write_all(b"x").is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
    let url = |path: &str| format!("http://127.0.0.1:{port}/{path}");
    let (none, slow) = (url("none"), url("slow"));
    let out = dir.curl(&["-Z", "--fail-early", "-f", &slow, &none, &slow]);
    assert_eq!(out.status.code(), Some(22), "{out:?}");
}

#[test]
fn only_a_regular_file_goes_after_an_error() {
    let dir = Dir::new("fifo");
    let (url, _) = site(|_| reply("500 No", "", "bad"));
    let fifo = dir.0.join("fifo");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let mut other = fs::File::options();
    let _other = other.read(true).write(true).open(&fifo).unwrap();
    let args = ["--remove-on-error", "--fail-with-body", &url, "-o"];
    for (name, stays) in [("fifo", true), ("file", false)] {
        let out = dir.curl(&[&args[..], &[name]].concat());
        assert_eq!(out.status.code(), Some(22), "{out:?}");
        assert_eq!(dir.0.join(name).exists(), stays, "{name}");
    }
}

/// An HTTPS server that asks for a certificate, and answers whether one
/// came.
fn secure(to: Option<String>) -> String {
    let port = listen(move |stream| {
        let mut site = fixture::Site::default();
        site.asks = true;
        // A client can leave during the handshake too.
        let Ok(tls) = fixture::accept(stream, &site) else {
            return;
        };
        let known = tls.known;
        let mut input = BufReader::new(tls);
        loop {
            if head(&mut input).is_empty() {
                return;
            }
            let answer = match &to {
                Some(to) => reply("302 Found", &format!("Location: {to}\r\n"), ""),
                None => reply("200 OK", "", if known { "known " } else { "unknown " }),
            };
            if input.get_mut().write_all(&answer).is_err() {
                return;
            }
        }
    });
    format!("https://127.0.0.1:{port}/")
}

/// As curl 8.24.0 has it. 8.14.1 shows the certificate to every server.
#[test]
fn a_redirect_takes_no_certificate_along() {
    let dir = Dir::new("certificate");
    dir.write("cert", fixture::identity());
    dir.write("key", fixture::key());
    let der = |data: Vec<u8>| if data[0] == 48 { "DER" } else { "PEM" };
    let (kind, key) = (der(fixture::identity()), der(fixture::key()));
    let own = ["--cert", "cert", "--cert-type", kind, "--key", "key"];
    let own = [&own[..], &["--key-type", key, "-kL"]].concat();
    let last = secure(None);
    let first = secure(Some(last.clone()));
    let (plain, _) = site({
        let to = format!("Location: {last}\r\n");
        move |_| reply("302 Found", &to, "")
    });
    // A connection from before the redirect does not serve after it, or the
    // other way around.
    for (args, want) in [
        (&[&last[..]][..], "known "),
        (&[&first], "unknown "),
        (&["--location-trusted", &first], "unknown "),
        (&[&plain], "unknown "),
        (&[&first, &last], "unknown known "),
        (&[&last, &first], "known unknown "),
    ] {
        let out = dir.curl(&[&own[..], args].concat());
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{out:?}");
    }
}

#[test]
fn a_login_stays_with_its_server() {
    let dir = Dir::new("login");
    // The Base64 forms of first:one, second:two, url:typed, and cli:x.
    let [first, second, typed, cli] = [
        "Zmlyc3Q6b25l",
        "c2Vjb25kOnR3bw==",
        "dXJsOnR5cGVk",
        "Y2xpOng=",
    ];
    let own = "machine 127.0.0.1 login first password one\n";
    dir.write("one", own);
    let both = format!("{own}machine localhost login second password two\n");
    dir.write("both", both);
    let (last, log) = site(|_| reply("200 OK", "", ""));
    let to = last.replace("127.0.0.1", "localhost");
    let to = format!("Location: {to}/\r\n");
    let (url, before) = site(move |_| reply("302 Found", &to, ""));
    let with_login = url.replace("//", "//url:typed@");
    let login = |log: &Log| {
        let head = log.lock().unwrap().pop().unwrap();
        let row = head.lines().find_map(|l| l.strip_prefix("Authorization: "));
        row.map_or("", |row| row.strip_prefix("Basic ").unwrap())
            .to_owned()
    };
    for (args, start, end) in [
        (&["--netrc-file", "both", &url[..]][..], first, second),
        (&["--netrc-file", "one", &url], first, ""),
        (&["-u", "cli:x", &url], cli, cli),
        (&[&with_login], typed, ""),
    ] {
        for option in ["--location-trusted", "-L"] {
            let out = dir.curl(&[&["-4", option], args].concat());
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let end = if (option, end) == ("-L", cli) {
                ""
            } else {
                end
            };
            assert_eq!(login(&before), start, "{option} {args:?}");
            assert_eq!(login(&log), end, "{option} {args:?}");
        }
    }
}

#[test]
fn each_operation_asks_for_cookies() {
    let dir = Dir::new("cookies");
    let (url, log) = site(|_| reply("200 OK", "Set-Cookie: s=1\r\n", ""));
    let out = dir.curl(&[
        "-b", "none", &url, "--next", &url, "--next", "-b", "x", &url,
    ]);
    assert_eq!(out.status.code(), Some(0));
    let log = log.lock().unwrap();
    let sent: Vec<_> = log.iter().map(|h| h.contains("Cookie: s=1")).collect();
    assert_eq!(sent, [false, false, true]);
}

#[test]
fn a_redirect_from_http_to_ftp_keeps_what_the_first_one_settled() {
    let dir = Dir::new("ftp");
    let to = ftp(b"0123456789", true) + "/f";
    let (url, log) = site(move |head| match head.contains(" /first ") {
        true => reply("303 See Other", "Location: /second\r\n", ""),
        false => reply("307 Temporary Redirect", &format!("Location: {to}\r\n"), ""),
    });
    dir.write("m", "upload");
    // A 303 ends the upload, so what follows is a download over any protocol.
    let out = dir.curl(&["-L", "-T", "m", &format!("{url}/first")]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(out.stdout, b"0123456789");
    assert!(log.lock().unwrap()[1].contains("GET /second "));
    // The headers of the redirect are a part of the output, but not of the file
    // whose size the FTP server told.
    let url = format!("{url}/second");
    let head = |text: &[u8]| {
        let text = String::from_utf8_lossy(text).into_owned();
        assert!(text.starts_with("HTTP/1.1 307 "), "{text}");
        text.split_once("\r\n\r\n").unwrap().1.to_owned()
    };
    let write = ["-L", "-i", "-w", "%{size_download}"];
    let out = dir.curl(&[&write[..], &[&url]].concat());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(head(&out.stdout), "012345678910");
    let out = dir.curl(&[&write[..], &["-o", "f", &url]].concat());
    assert_eq!(out.stdout, b"10", "{out:?}");
    assert_eq!(head(&dir.read("f")), "0123456789");
}

#[test]
fn a_file_with_headers_does_not_tell_where_to_resume() {
    let dir = Dir::new("headed");
    let to = ftp(b"0123456789", true) + "/f";
    let (url, _) = site(move |_| reply("302 Found", &format!("Location: {to}\r\n"), ""));
    let had = b"HTTP/1.1 302 Found\r\n\r\n0123";
    dir.write("f", had);
    let resume = ["-L", "-C", "-", "-o", "f", &url];
    let out = dir.curl(&[&["-i"][..], &resume].concat());
    assert_eq!(out.status.code(), Some(36), "{out:?}");
    assert_eq!(dir.read("f"), had);
    dir.write("f", "0123");
    let out = dir.curl(&[&["-i"][..], &resume].concat());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(dir.read("f").ends_with(b"456789"));
}

#[test]
fn a_resumed_file_gets_nothing_from_an_empty_source() {
    let dir = Dir::new("empty");
    let port = listen(|stream| drop(BufReader::new(&stream).read_line(&mut String::new())));
    dir.write("f", "0123");
    let url = format!("gopher://127.0.0.1:{port}/0x");
    let out = dir.curl(&["-C", "-", "-o", "f", &url]);
    assert_eq!(out.status.code(), Some(36), "{out:?}");
    assert_eq!(dir.read("f"), b"0123");
}

#[test]
fn a_telnet_server_writes_nothing_to_the_terminal_of_the_trace() {
    let dir = Dir::new("tame");
    let port = listen(|stream| {
        let text = b"\xff\xfa\x18\x00\x1b]0;x\x07\xff\xf0";
        (&stream).write_all(text).unwrap();
    });
    let out = dir.curl(&["-v", &format!("telnet://127.0.0.1:{port}")]);
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(told.contains("\".]0;x.\""), "{told}");
}

/// An IMAP server with one message, and what it hears.
fn imap() -> (String, Log) {
    let log = Log::default();
    let seen = log.clone();
    let port = listen(move |stream| {
        let mut out = &stream;
        out.write_all(b"* OK ready\r\n").unwrap();
        for line in BufReader::new(&stream).lines() {
            let Ok(line) = line else { return };
            let (tag, command) = line.split_once(' ').unwrap();
            let more = match command.split(' ').next().unwrap() {
                "CAPABILITY" => "* CAPABILITY IMAP4rev1 AUTH=XOAUTH2 AUTH=PLAIN\r\n",
                "UID" => {
                    "* 7 FETCH (FLAGS (\\Seen))\r\n\
                     * 1 FETCH (UID 1 BODY[] {10}\r\n0123456789)\r\n"
                }
                "AUTHENTICATE" => "+ \r\n",
                _ => "",
            };
            let login = command.starts_with("AUTHENTICATE");
            seen.lock().unwrap().push(command.into());
            let end = match login {
                true => String::new(),
                false => format!("{tag} OK done\r\n"),
            };
            if out.write_all((more.to_owned() + &end).as_bytes()).is_err() {
                return;
            }
            if login {
                // One login is enough to see what it would tell.
                return;
            }
        }
    });
    (format!("127.0.0.1:{port}"), log)
}

#[test]
fn a_mailbox_is_the_one_of_the_url() {
    let dir = Dir::new("mailbox");
    let (server, log) = imap();
    let url = format!("imap://{server}/INBOX");
    let out = dir.curl(&[
        &url,
        "-X",
        "SELECT Archive",
        "--next",
        "-sS",
        &url,
        "-X",
        "EXPUNGE",
        "--next",
        "-sS",
        &url,
        "-X",
        "NOOP",
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let log = log.lock().unwrap();
    let want = [
        "CAPABILITY",
        "SELECT INBOX",
        "SELECT Archive",
        "SELECT INBOX",
        "EXPUNGE",
        "NOOP",
    ];
    assert_eq!(log[..6], want);
}

#[test]
fn a_mail_goes_on_where_the_file_ends() {
    let dir = Dir::new("mail");
    let (server, _) = imap();
    let url = format!("imap://{server}/INBOX;UID=1");
    // The server also tells about a message that no one asked for.
    for (had, status, has) in [
        ("0123", 0, "0123456789"),
        ("0123456789", 0, "0123456789"),
        ("0123456789ab", 36, "0123456789ab"),
    ] {
        dir.write("mail", had);
        let out = dir.curl(&["-C", "-", "-o", "mail", &url]);
        assert_eq!(out.status.code(), Some(status), "{out:?}");
        assert_eq!(dir.read("mail"), has.as_bytes());
    }
}

#[test]
fn a_redirect_takes_no_token_to_a_mailbox() {
    let dir = Dir::new("token");
    let (server, log) = imap();
    let to = format!("Location: imap://ann@{server}/INBOX\r\n");
    let (url, _) = site(move |_| reply("302 Found", &to, ""));
    let common = ["--proto-redir", "=all", "--oauth2-bearer", "tok"];
    for (option, tells) in [("-L", false), ("--location-trusted", true)] {
        log.lock().unwrap().clear();
        let out = dir.curl(&[&[option][..], &common, &[&url]].concat());
        assert_ne!(out.status.code(), Some(0), "{out:?}");
        let log = log.lock().unwrap();
        let told = log.iter().any(|line| line.starts_with("AUTHENTICATE"));
        assert_eq!(told, tells, "{option} {log:?}");
    }
}

#[test]
fn a_websocket_ends_on_both_sides() {
    let dir = Dir::new("socket");
    let (seen, heard) = mpsc::channel();
    let port = listen(move |stream| {
        let mut input = BufReader::new(&stream);
        head(&mut input);
        let start = b"HTTP/1.1 101 Go on\r\n\r\n\x81\x02hi\x88\x05\x03\xe8bye";
        (&stream).write_all(start).unwrap();
        // This server waits for the client to end the connection too.
        let mut frame = [0; 8];
        input.read_exact(&mut frame).unwrap();
        seen.send(frame).unwrap();
        let _ = input.read(&mut [0]);
    });
    let out = dir.curl(&[&format!("ws://127.0.0.1:{port}/")]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(out.stdout, b"hi\x03\xe8bye");
    let heard = heard.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!(heard[..2], [0x88, 0x82]);
    let code = [heard[6] ^ heard[2], heard[7] ^ heard[3]];
    assert_eq!(code, [3, 0xe8]);
}

/// Two names that differ only after a "#" are two files on the other side too.
#[test]
fn an_upload_keeps_its_whole_name() {
    let dir = Dir::new("name");
    fs::create_dir(dir.0.join("backup")).unwrap();
    dir.write("backup/report", "kept");
    let (url, log) = site(|_| reply("201 Made", "", ""));
    let file = format!("file://{}/backup/", dir.0.display());
    for name in ["report#2", "report?3", "report%234"] {
        dir.write(name, name);
        let out = dir.curl(&["-T", name, &file, "-T", name, &format!("{url}/")]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(dir.read(&format!("backup/{name}")), name.as_bytes());
    }
    assert_eq!(dir.read("backup/report"), b"kept");
    let log = log.lock().unwrap();
    let asked = log.iter().map(|head| head.split(' ').nth(1).unwrap());
    let want = ["/report%232", "/report%3f3", "/report%25234"];
    assert_eq!(asked.collect::<Vec<_>>(), want);
}

/// The original takes 0 for no mode at all, and lets everyone read the file.
#[test]
fn a_file_that_no_one_may_read_starts_that_way() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("mode");
    dir.write("in", "secret");
    let url = format!("file://{}/out", dir.0.display());
    let out = dir.curl(&["--create-file-mode", "000", "-T", "in", &url]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let meta = fs::metadata(dir.0.join("out")).unwrap();
    assert_eq!((meta.permissions().mode() & 0o777, meta.len()), (0, 6));
}

/// An HTTPS server that answers a request, with its body, and closes.
fn covered(answer: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static) -> u16 {
    listen(move |stream| {
        let Ok(tls) = fixture::accept(stream, &fixture::Site::default()) else {
            return;
        };
        let mut input = BufReader::new(tls);
        let head = head(&mut input);
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "));
        let mut body = vec![0; length.map_or(0, |n| n.parse().unwrap())];
        if !head.is_empty() && input.read_exact(&mut body).is_ok() {
            let _ = input.get_mut().write_all(&answer(&body));
        }
    })
}

#[test]
fn a_place_that_a_server_took_back_does_not_return() {
    let dir = Dir::new("place");
    let own = covered(|_| reply("200 OK", "", "own "));
    let other = covered(|_| reply("200 OK", "Alt-Svc: clear\r\n", "other "));
    let time = "\"20990101 00:00:00\"";
    dir.write(
        "places",
        format!("h1 127.0.0.1 {own} h1 127.0.0.1 {other} {time} 0 0\n"),
    );
    let url = format!("https://127.0.0.1:{own}/");
    let args = |name| ["-k", "--http1.1", "--alt-svc", name, &url];
    // Another spelling is the same file.
    let next = ["--next", "-sS"];
    let out = dir.curl(&[&args("places")[..], &next, &args("./places")].concat());
    assert_eq!(out.stdout, b"other own ", "{out:?}");
    let left = String::from_utf8(dir.read("places")).unwrap();
    assert!(!left.contains("h1 "), "{left}");
}

#[test]
fn a_cookie_that_a_server_replaced_does_not_return() {
    let dir = Dir::new("cookie");
    let (url, log) = site(|_| reply("200 OK", "Set-Cookie: a=new\r\n", ""));
    dir.write("jar", "127.0.0.1\tFALSE\t/\tFALSE\t0\ta\told\n");
    let args = ["-b", "jar", "-c", "jar", &url];
    let out = dir.curl(&[&args[..], &["--next", "-sS"], &args].concat());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let log = log.lock().unwrap();
    assert!(log[0].contains("Cookie: a=old") && log[1].contains("Cookie: a=new"));
    assert!(dir.read("jar").ends_with(b"\ta\tnew\n"));
}

/// The original empties the file that the link leads to, in a directory that
/// takes no new file too.
#[test]
fn a_new_jar_takes_the_place_of_a_link() {
    let dir = Dir::new("link");
    let (url, _) = site(|_| reply("200 OK", "Set-Cookie: a=new\r\n", ""));
    dir.write("real", "text");
    std::os::unix::fs::symlink("real", dir.0.join("jar")).unwrap();
    let out = dir.curl(&["-c", "jar", &url]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(dir.read("real"), b"text");
    assert!(dir.read("jar").ends_with(b"\ta\tnew\n"));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

/// The new file has another name until it is whole, and that one is no longer.
#[test]
fn a_jar_can_have_the_longest_name() {
    let dir = Dir::new("longest");
    let (url, _) = site(|_| reply("200 OK", "Set-Cookie: a=new\r\n", ""));
    let name = "j".repeat(255);
    dir.write(&name, "");
    let out = dir.curl(&["-c", &name, &url]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(dir.read(&name).ends_with(b"\ta\tnew\n"));
}

/// Root can write there, so this is for the other users.
#[test]
fn a_file_behind_a_link_stays_where_no_new_one_can_be() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("closed");
    let (url, _) = site(|_| reply("200 OK", "Set-Cookie: a=new\r\n", ""));
    dir.write("real", "text that is longer than a new jar, ".repeat(9));
    let old = dir.read("real");
    let closed = dir.0.join("closed");
    fs::create_dir(&closed).unwrap();
    std::os::unix::fs::symlink("../real", closed.join("link")).unwrap();
    fs::write(closed.join("jar"), &old).unwrap();
    let mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let free = fs::write(closed.join("new"), "").is_ok();
    let args = ["--no-silent", "-c", "closed/link", &url];
    let out = dir.curl(&[&args[..], &["--next", "-c", "closed/jar", &url]].concat());
    mode(0o755);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    if free {
        return;
    }
    assert_eq!(dir.read("real"), old);
    let jar = dir.read("closed/jar");
    assert!(jar.starts_with(b"# Netscape") && jar.ends_with(b"\ta\tnew\n"));
    let error = String::from_utf8(out.stderr).unwrap();
    let words = error.split_whitespace().filter(|word| *word != "Warning:");
    let error = words.collect::<Vec<_>>().join(" ");
    let want = "failed to save cookies in closed/link: Permission denied";
    assert!(error.contains(want), "{error}");
}

/// The program of --libcurl does with the cookies what the command does.
#[test]
fn a_program_keeps_cookies_to_their_operation() {
    let dir = Dir::new("program");
    let (url, _) = site(|_| reply("200 OK", "", ""));
    let args = ["--libcurl", "-", "-e", "x", "-c", "jar", &url, "--next"];
    let program = |rest: &[&str]| {
        let out = dir.curl(&[&args[..], rest].concat());
        String::from_utf8(out.stdout).unwrap()
    };
    let alone = program(&["-sS", &url]);
    let fresh = "  curl_easy_cleanup(hnd);\n  hnd = curl_easy_init();\n";
    assert!(alone.contains(fresh), "{alone}");
    let shared = program(&["-sS", "-b", "jar", &url]);
    let kept = "  curl_easy_reset(hnd);\n  curl_easy_setopt(hnd, CURLOPT_COOKIEJAR, \"jar\");\n";
    assert!(shared.contains(kept), "{shared}");
}

#[test]
fn a_token_waits_for_the_server_to_ask() {
    let dir = Dir::new("asked");
    let (url, log) = site(|head| match head.contains("Authorization: Bearer x\r\n") {
        true => reply("200 OK", "", "in"),
        false => reply("401 No", "WWW-Authenticate: Basic, Bearer\r\n", "out"),
    });
    let args = ["--anyauth", "-u", "a:b", "--oauth2-bearer", "x", &url];
    let out = dir.curl(&args);
    assert_eq!(out.stdout, b"in", "{out:?}");
    let log = log.lock().unwrap();
    assert!(log.len() == 2 && !log[0].contains("Authorization"));
}

/// Answer a question of DNS over HTTPS with the loopback address of its kind. The first
/// one for a kind in `fails` gets an error.
fn name_server(asked: Arc<Mutex<Vec<u8>>>, fails: &'static [u8]) -> u16 {
    covered(move |question| {
        let kind = question[question.len() - 3];
        let mut asked = asked.lock().unwrap();
        let first = !asked.contains(&kind);
        asked.push(kind);
        if first && fails.contains(&kind) {
            return reply("500 No", "", "");
        }
        let address: &[u8] = match kind {
            28 => &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            _ => &[127, 0, 0, 1],
        };
        // The header says that one answer follows the question, whose name it has.
        let mut out = question.to_vec();
        (out[2], out[3], out[7]) = (0x81, 0x80, 1);
        out.extend([0xc0, 12, 0, kind, 0, 1, 0, 0, 0, 9, 0, address.len() as u8]);
        out.extend(address);
        let length = out.len();
        let kind = "Content-Type: application/dns-message";
        let head = format!("HTTP/1.1 200 OK\r\n{kind}\r\nContent-Length: {length}\r\n\r\n");
        [head.as_bytes(), &out].concat()
    })
}

#[test]
fn a_lookup_of_one_kind_of_address_does_not_stand_for_the_other() {
    let dir = Dir::new("kinds");
    let asked = Arc::default();
    let server = name_server(Arc::clone(&asked), &[]);
    let names = format!("https://127.0.0.1:{server}/");
    let listener = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        head(&mut BufReader::new(&stream));
        let _ = stream.write_all(&reply("200 OK", "", "six"));
    });
    let url = format!("http://a.test:{port}/");
    let args = ["--doh-insecure", "--doh-url", &names, &url];
    let out = dir.curl(&[&["-4"], &args[..], &["--next", "-sS", "-6"], &args].concat());
    // Nothing waits at the IPv4 address.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(out.stdout, b"six");
    assert_eq!(*asked.lock().unwrap(), [1, 28]);
}

#[test]
fn a_failed_lookup_does_not_stand_for_no_address() {
    let dir = Dir::new("missed");
    let asked = Arc::default();
    let server = name_server(Arc::clone(&asked), &[28]);
    let names = format!("https://127.0.0.1:{server}/");
    let args = ["--doh-insecure", "--doh-url", &names, "-w", "%{exitcode} "];
    let url = "http://a.test:1/";
    let next = ["--next", "-s"];
    let out = dir.curl(&[&args[..], &[url, url], &next, &["-6"], &args, &[url]].concat());
    // Nothing waits at either address. The second transfer asks for nothing.
    assert_eq!(out.stdout, b"7 7 7 ", "{out:?}");
    let mut asked = asked.lock().unwrap().clone();
    asked[..2].sort();
    assert_eq!(asked, [1, 28, 28]);
}

#[test]
fn a_silent_name_server_takes_no_more_time_than_there_is() {
    let dir = Dir::new("silent");
    let port = listen(|stream| drop((&stream).read_to_end(&mut Vec::new())));
    let names = format!("https://127.0.0.1:{port}/");
    let proxy = format!("127.0.0.1:{port}");
    let start = Instant::now();
    let args = ["-m", "1", "--doh-url", &names, "--socks5", &proxy];
    // A system without a file of authorities would not ask at all.
    let out = dir.curl(&[&args[..], &["--doh-insecure", "http://a.test/"]].concat());
    assert_eq!(out.status.code(), Some(28), "{out:?}");
    assert!(start.elapsed() < Duration::from_secs(6));
}

/// The address of the proxy says nothing about the server, which has PASV alone.
#[test]
fn an_old_ftp_server_answers_through_a_proxy_with_ipv6() {
    let dir = Dir::new("old");
    let listener = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let socks = |stream: &TcpStream| {
        let mut stream = stream;
        stream.read_exact(&mut [0; 3]).unwrap();
        stream.write_all(&[5, 0]).unwrap();
        let mut place = [0; 10];
        stream.read_exact(&mut place).unwrap();
        stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        place
    };
    let peer = thread::spawn(move || {
        let (control, _) = listener.accept().unwrap();
        socks(&control);
        let mut out = &control;
        let mut data = None;
        out.write_all(b"220 ready\r\n").unwrap();
        for line in BufReader::new(&control).lines() {
            let Ok(line) = line else { return };
            let answer = match line.split(' ').next().unwrap() {
                "USER" => "230 in",
                "EPSV" => "500 what",
                "PASV" => {
                    out.write_all(b"227 go (127,0,0,1,1,2)\r\n").unwrap();
                    let next = listener.accept().unwrap().0;
                    assert_eq!(socks(&next)[4..], [127, 0, 0, 1, 1, 2]);
                    data = Some(next);
                    continue;
                }
                "SIZE" => "213 4",
                "RETR" => {
                    out.write_all(b"150 go\r\n").unwrap();
                    data.take().unwrap().write_all(b"file").unwrap();
                    "226 done"
                }
                _ => "200 fine",
            };
            let _ = out.write_all(format!("{answer}\r\n").as_bytes());
        }
    });
    let proxy = format!("socks5://[::1]:{port}");
    let out = dir.curl(&["-x", &proxy, "ftp://127.0.0.1/f"]);
    assert_eq!(
        (out.status.code(), &out.stdout[..]),
        (Some(0), &b"file"[..]),
        "{out:?}"
    );
    peer.join().unwrap();
}

/// The original empties the file, whatever its size, and has nothing left to send.
#[test]
fn a_file_survives_an_upload_to_itself() {
    let dir = Dir::new("itself");
    // A large file is read as it goes out.
    for size in [100, (1 << 20) + 5] {
        let data: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        for name in ["file", "hard", "soft"] {
            for old in ["file", "hard", "soft"] {
                let _ = fs::remove_file(dir.0.join(old));
            }
            dir.write("file", &data);
            fs::hard_link(dir.0.join("file"), dir.0.join("hard")).unwrap();
            std::os::unix::fs::symlink("file", dir.0.join("soft")).unwrap();
            let url = format!("file://{}/{name}", dir.0.display());
            let out = dir.curl(&["-T", "file", &url]);
            assert_eq!(out.status.code(), Some(0), "{size} {name} {out:?}");
            assert!(dir.read("file") == data, "{size} {name}");
        }
        // Another file still loses what it had.
        dir.write("other", vec![b'x'; size + 10]);
        let url = format!("file://{}/other", dir.0.display());
        assert_eq!(dir.curl(&["-T", "file", &url]).status.code(), Some(0));
        assert!(dir.read("other") == data, "{size}");
    }
}

/// The original takes any number of messages, each below the limit.
#[test]
fn all_messages_together_have_the_largest_size() {
    let dir = Dir::new("messages");
    let port = listen(|mut stream| {
        let _ = stream.write_all(b"\x20\x02\0\0\x90\x03\0\x01\0");
        for _ in 0..5 {
            let message = [&b"\x30\xd8\x04\0\x01t"[..], &[b'x'; 597]].concat();
            let _ = stream.write_all(&message);
        }
        let _ = stream.write_all(b"\xe0\0");
        let _ = io::copy(&mut stream, &mut io::sink());
    });
    let url = format!("mqtt://127.0.0.1:{port}/t");
    for (most, code, size) in [("3000", 0, 3000), ("1000", 63, 600), ("599", 63, 0)] {
        let out = dir.curl(&["--max-filesize", most, &url]);
        assert_eq!(out.status.code(), Some(code), "{most} {out:?}");
        assert_eq!(out.stdout.len(), size, "{most}");
    }
}

/// An RTSP server that answers each request with what `answer` makes of it.
fn player(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> (String, Log) {
    let log = Log::default();
    let seen = log.clone();
    let port = listen(move |stream| {
        let mut input = BufReader::new(&stream);
        let own = stream.peer_addr().unwrap().port();
        loop {
            let head = head(&mut input);
            let Some(number) = head.lines().find(|line| line.starts_with("CSeq: ")) else {
                return;
            };
            seen.lock().unwrap().push(format!("{own} {head}"));
            let reply = answer(&head);
            let (status, rest) = reply.split_once("\r\n").unwrap();
            let reply = format!("RTSP/1.0 {status}\r\n{number}\r\n{rest}");
            let _ = (&stream).write_all(reply.as_bytes());
        }
    });
    (format!("rtsp://127.0.0.1:{port}/"), log)
}

/// The original adds the header of the reply to the file, and then refuses the reply.
#[test]
fn a_first_part_stays_without_a_second_one() {
    let dir = Dir::new("part");
    let (url, _) = player(|_| "200 OK\r\n\r\n".into());
    dir.write("part", "12345");
    for offset in ["5", "-"] {
        let out = dir.curl(&["-i", "-C", offset, "-o", "part", &url]);
        assert_eq!(out.status.code(), Some(33), "{out:?}");
        assert_eq!(dir.read("part"), b"12345");
    }
}

/// NTLM logs one connection in, so its answer goes over the one that has the challenge. The
/// original opens a new one for each request, and never gets in.
#[test]
fn a_connection_stays_for_its_challenge() {
    let dir = Dir::new("challenge");
    for more in [
        "\r\n",
        "Content-Length: 0\r\n\r\n",
        "Content-Length: 3\r\n\r\nabc",
    ] {
        let (url, log) = player(move |head| {
            if head.contains("NTLM TlRMTVNTUAADAAAA") {
                return "200 OK\r\n\r\n".into();
            }
            let zeros = "A".repeat(27);
            let ask = format!("WWW-Authenticate: NTLM TlRMTVNTUAACAAAA{zeros}=");
            format!("401 Who\r\n{ask}\r\n{more}")
        });
        let args = ["--ntlm", "-u", "a:b", "-w", "%{response_code}", &url];
        let out = dir.curl(&args);
        assert_eq!(out.stdout, b"200", "{more:?} {out:?}");
        let log = log.lock().unwrap();
        let ports: Vec<_> = log.iter().map(|head| head.split(' ').next()).collect();
        assert!(ports.len() == 2 && ports[0] == ports[1], "{more:?} {log:?}");
    }
}

/// An LDAP server that takes every login and finds nothing. The log has the type of each request,
/// and whether it asks for the mechanisms of SASL.
fn directory(stalls: bool) -> (String, Log) {
    let log = Log::default();
    let seen = log.clone();
    let port = listen(move |mut stream| loop {
        let mut start = [0; 2];
        if stream.read_exact(&mut start).is_err() {
            return;
        }
        let mut rest = vec![0; usize::from(start[1])];
        stream.read_exact(&mut rest).unwrap();
        let (number, kind) = (rest[2], rest[3]);
        let ways = rest.windows(9).any(|w| w == b"supported");
        seen.lock().unwrap().push(format!("{kind:x} {ways}"));
        let mut say = |own: &[u8]| {
            let size = own.len() as u8 + 3;
            let _ = stream.write_all(&[&[0x30, size, 2, 1, number][..], own].concat());
        };
        match kind {
            0x60 => say(b"\x61\x07\x0a\x01\0\x04\0\x04\0"),
            0x63 => {
                if ways {
                    let own = b"\x04\x17supportedSASLMechanisms\x31\x07\x04\x05PLAIN";
                    say(&[&b"\x64\x28\x04\0\x30\x24\x30\x22"[..], own].concat());
                } else if stalls {
                    thread::sleep(Duration::from_secs(8));
                }
                say(b"\x65\x07\x0a\x01\0\x04\0\x04\0");
            }
            _ => return,
        }
    });
    (format!("ldap://127.0.0.1:{port}/x"), log)
}

/// The original takes the connection of the simple login.
#[test]
fn another_kind_of_login_opens_its_own_connection() {
    let dir = Dir::new("anyauth");
    let (url, log) = directory(false);
    let login = ["-w", "%{num_connects}", "-u", "a:b", &url];
    let next = ["--next", "-sS"];
    let out = dir.curl(&[&login[..], &next, &login, &next, &["--anyauth"], &login].concat());
    assert_eq!(out.stdout, b"101", "{out:?}");
    assert!(log.lock().unwrap().contains(&"63 true".into()));
}

#[test]
fn a_transfer_that_is_too_slow_ran_out_of_time() {
    let dir = Dir::new("slow");
    let (ldap, _) = directory(true);
    let mail = listen(|stream| {
        let mut input = BufReader::new(&stream);
        let _ = (&stream).write_all(b"+OK\r\n");
        let mut line = String::new();
        while input.read_line(&mut line).is_ok_and(|n| n > 0) {
            let last = line.starts_with("RETR");
            let _ = (&stream).write_all(if last { b"+OK\r\nabc\r\n" } else { b"+OK\r\n" });
            if line.starts_with("CAPA") {
                let _ = (&stream).write_all(b"USER\r\n.\r\n");
            }
            line.clear();
        }
    });
    for url in [ldap, format!("pop3://a:b@127.0.0.1:{mail}/1")] {
        let out = dir.curl(&["--speed-time", "1", &url]);
        assert_eq!(out.status.code(), Some(28), "{out:?}");
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(text.contains("Operation too slow"), "{text}");
    }
}

/// What came through a pipe is gone, so no other request says that it is the
/// upload. The reference sends an empty one after --retry.
#[test]
fn a_pipe_goes_out_once() {
    let bodies = Log::default();
    let seen = bodies.clone();
    let port = listen(move |stream| {
        let mut input = BufReader::new(&stream);
        loop {
            let head = head(&mut input);
            if head.is_empty() {
                return;
            }
            let mut body = String::new();
            while !body.ends_with("0\r\n\r\n") {
                input.read_line(&mut body).unwrap();
            }
            seen.lock().unwrap().push(body);
            let answer = match head.starts_with("PUT /moved") {
                true => reply("307 Moved", "Location: /new\r\n", ""),
                false => reply("503 Busy", "", ""),
            };
            (&stream).write_all(&answer).unwrap();
        }
    });
    let dir = Dir::new("pipe");
    for (path, args) in [("moved", &["-L"][..]), ("busy", &["--retry", "3"])] {
        let url = format!("http://127.0.0.1:{port}/{path}");
        let mut child = dir.command(&[args, &["-H", "Expect:", "-T", "-", &url]].concat());
        let mut child = child.stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"hi").unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(65), "{path}");
        let bodies = std::mem::take(&mut *bodies.lock().unwrap());
        assert_eq!(bodies, ["2\r\nhi\r\n0\r\n\r\n"], "{path}");
    }
}

/// The target of an upload is emptied only when its bytes are safe, whatever name
/// or option they come by. The reference leaves an empty file, or fills the disk.
#[test]
fn standard_input_survives_its_own_url() {
    let dir = Dir::new("input");
    let url = format!("file://{}/own", dir.0.display());
    for (args, left) in [
        (&[][..], "one\ntwo\n"),
        (&["--crlf"], "one\r\ntwo\r\n"),
        (&["-C", "4"], "one\ntwo\ntwo\n"),
    ] {
        dir.write("own", "one\ntwo\n");
        let mut command = dir.command(&[args, &["-T", "-", &url]].concat());
        let input = fs::File::open(dir.0.join("own")).unwrap();
        assert!(command.stdin(input).status().unwrap().success());
        assert_eq!(dir.read("own"), left.as_bytes(), "{args:?}");
    }
    let mut command = dir.command(&["-T", "-", &url]);
    let input = fs::File::open(&dir.0).unwrap();
    assert_eq!(
        command.stdin(input).output().unwrap().status.code(),
        Some(26)
    );
}

/// What the pinned curl gives of a file with 13 bytes.
#[test]
fn a_range_of_a_file() {
    let dir = Dir::new("file-range");
    dir.write("f", "abcdefghijklm");
    let url = format!("file://{}/f", dir.0.display());
    for (args, status, want) in [
        (["-r", "4-6"], 0, "efg"),
        (["-r", "9-99"], 0, "jklm"),
        (["-r", "-3"], 0, "klm"),
        (["-r", "4"], 0, "efghijklm"),
        (["-r", "0-1,4-5"], 0, "ab"),
        (["-r", "13-"], 0, ""),
        (["-r", "1-99999999999999999999"], 0, "bcdefghijklm"),
        (["-r", "6-4"], 33, ""),
        (["-r", "14-"], 36, ""),
        (["-C", "14"], 36, ""),
    ] {
        let out = dir.curl(&[&args[..], &[&url]].concat());
        assert_eq!(out.status.code(), Some(status), "{args:?}");
        assert_eq!(out.stdout, want.as_bytes(), "{args:?}");
    }
    let out = dir.curl(&["-D", "head", &url]);
    assert_eq!(out.stdout, b"abcdefghijklm");
    let head = String::from_utf8(dir.read("head")).unwrap();
    let start = "Content-Length: 13\r\nAccept-ranges: bytes\r\nLast-Modified: ";
    assert!(
        head.starts_with(start) && head.ends_with(" GMT\r\n\r\n"),
        "{head}"
    );
}

/// A server that replies and goes away has not taken the upload, unless it said
/// that it would go.
#[test]
fn a_reply_does_not_stand_for_the_rest_of_an_upload() {
    let port = listen(|mut stream| {
        let head = head(&mut BufReader::new(&stream));
        let close = if head.contains("/close") {
            "Connection: close\r\n"
        } else {
            ""
        };
        stream.write_all(&reply("200 OK", close, "ok")).unwrap();
        // What is still to be read makes this a reset.
        thread::sleep(Duration::from_millis(200));
    });
    let dir = Dir::new("half");
    dir.write("large", vec![b'x'; 20_000_000]);
    for (path, status) in [("stay", 55), ("close", 0)] {
        let url = format!("http://127.0.0.1:{port}/{path}");
        for name in ["-", "large"] {
            let mut command = dir.command(&["-H", "Expect:", "-T", name, &url]);
            let input = fs::File::open(dir.0.join("large")).unwrap();
            let done = command.stdin(input).output().unwrap();
            assert_eq!(done.status.code(), Some(status), "{path} {name}: {done:?}");
            assert_eq!(done.stdout, b"ok");
        }
    }
}

/// HTTP/1.0 needs the length of a pipe, which the meter counts as the server does.
#[test]
fn the_meter_knows_an_upload_that_was_measured() {
    let (url, log) = site(|_| reply("200 OK", "Connection: close\r\n", "ok"));
    let dir = Dir::new("measured");
    let mut command = dir.command(&["--no-silent", "-0", "-T", "-", &url]);
    let input = Stdio::piped();
    let mut child = command.stdin(input).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"four").unwrap();
    let done = child.wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert!(log.lock().unwrap()[0].contains("Content-Length: 4\r\n"));
    let text = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(text.contains("100     6  100     2  100     4"), "{text}");
}

/// What a server of RTMP says until a stream begins, and a message of its own.
fn media(kind: u8, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32).to_be_bytes();
    [&[4, 0, 0, 0], &size[1..], &[kind, 1, 0, 0, 0], body].concat()
}
fn media_status(level: &str, code: &str) -> Vec<u8> {
    let text = |text: &str| [&[0, text.len() as u8], text.as_bytes()].concat();
    let field = |name: &str, value: &str| [&text(name)[..], &[2], &text(value)].concat();
    let facts = [field("level", level), field("code", code)].concat();
    let parts = [
        &[2][..],
        &text("onStatus"),
        &[0; 9],
        &[5, 3],
        &facts,
        &[0, 0, 9],
    ];
    media(20, &parts.concat())
}
fn media_start(code: &str) -> Vec<u8> {
    let result = |number: f64| {
        let number = number.to_be_bytes();
        let one = 1_f64.to_be_bytes();
        media(
            20,
            &[&b"\x02\0\x07_result\0"[..], &number, &[5, 0], &one].concat(),
        )
    };
    // An upload gives two commands before the one for the stream, whose answer has its number.
    let made = if code.contains("Publish") { 4.0 } else { 2.0 };
    [
        [&[3][..], &[0; 2 * 1536]].concat(),
        media(1, &100_000_u32.to_be_bytes()),
        result(1.0),
        result(made),
        media_status("status", code),
    ]
    .concat()
}

/// The original reports success.
#[test]
fn a_stream_that_is_refused_at_its_end_is_no_success() {
    let dir = Dir::new("refused");
    dir.write(
        "film",
        b"FLV\x01\x05\0\0\0\x09\0\0\0\0\x08\0\0\x01\0\0\0\0\0\0\0a\0\0\0\x0c",
    );
    for (level, code, want) in [
        ("status", "NetStream.Unpublish.Success", 0),
        ("error", "NetStream.Publish.Rejected", 2),
    ] {
        let port = listen(move |mut stream| {
            stream
                .write_all(&media_start("NetStream.Publish.Start"))
                .unwrap();
            let mut heard = Vec::<u8>::new();
            let mut piece = [0; 4096];
            while !heard.windows(12).any(|part| part == b"deleteStream") {
                match stream.read(&mut piece).unwrap() {
                    0 => return,
                    count => heard.extend(&piece[..count]),
                }
            }
            stream.write_all(&media_status(level, code)).unwrap();
        });
        let out = dir.curl(&["-T", "film", &format!("rtmp://127.0.0.1:{port}/a/b")]);
        assert_eq!(out.status.code(), Some(want), "{out:?}");
        let text = String::from_utf8(out.stderr).unwrap();
        assert_eq!(text.contains(code), want > 0, "{text}");
    }
}

#[test]
fn a_recording_ends_with_a_whole_tag() {
    const SIZE: usize = 15_000 + 15;
    let own = [
        &[9, 0, 0x3a, 0x98, 0, 0, 0, 0, 0, 0, 0][..],
        &[7; 15_000],
        &[0, 0, 0x3a, 0xa3],
    ];
    // Five messages, and one that has all the tags.
    let each = media(9, &[7; 15_000]).repeat(5);
    for sent in [each, media(22, &own.concat().repeat(5))] {
        let dir = Dir::new("recording");
        let port = listen(move |mut stream| {
            let start = media_start("NetStream.Play.Start");
            let _ = stream.write_all(&[&start[..], &sent].concat());
            let _ = io::copy(&mut stream, &mut io::sink());
        });
        let url = format!("rtmp://127.0.0.1:{port}/a/b");
        let out = dir.curl(&["-m", "1", "--limit-rate", "25000", "-o", "f", &url]);
        assert_eq!(out.status.code(), Some(28), "{out:?}");
        let tags = dir.read("f").len() - 13;
        assert!(
            (SIZE..5 * SIZE).contains(&tags) && tags % SIZE == 0,
            "{tags}"
        );
    }
}
