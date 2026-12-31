//! Answers that have to be here as a whole, pictures and XML, from another server that is slow,
//! that stops in the middle, or that sends too much. Other clients get their answers meanwhile. And
//! what a style sheet may read, and how long it may take.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

const GIF: &[u8] = b"GIF89a\x07\0\x05\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x07\0\x05\0\0\x02\x06\x84\x8f\xa9\xcb\xed]\0;";
const XML: &[u8] = b"<a><b>one</b><b>two</b></a>";

/// What the server behind answers: by the first word of the path what, and by the second one how.
fn answer(mut stream: TcpStream) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let (mut body, kind) = match ["/gif/", "/room/", "/late/", "/small/"]
        .iter()
        .any(|own| head.contains(own))
    {
        true => (GIF, "image/gif"),
        false => (XML, "text/xml"),
    };
    let mut send = |bytes: &[u8]| {
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    };
    send(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {kind}\r\n").as_bytes());
    let length = format!("Content-Length: {}\r\n\r\n", body.len());
    if head.to_ascii_lowercase().contains("\r\nrange:") {
        body = &body[..1];
    }
    if head.starts_with("HEAD") {
        send(b"ETag: \"a\"\r\nLast-Modified: Mon, 06 Oct 2025 00:00:00 GMT\r\n");
        send(b"Accept-Ranges: bytes\r\n");
        send(length.as_bytes());
    } else if head.contains("/unsized") {
        send(b"\r\n");
        for piece in body.chunks(9) {
            send(piece);
            std::thread::sleep(Duration::from_millis(100));
        }
    } else if head.contains("/slow") {
        send(length.as_bytes());
        for piece in body.chunks(9) {
            send(piece);
            std::thread::sleep(Duration::from_millis(100));
        }
    } else if head.contains("/cut") {
        send(length.as_bytes());
        send(&body[..body.len() / 2]);
    } else if head.contains("/more") {
        send(b"\r\n");
        send(body);
        send(&[b' '; 100_000]);
    } else if head.contains("/declared") {
        send(b"Content-Length: 1000000\r\n\r\n");
        std::thread::sleep(Duration::from_millis(300));
    } else {
        send(b"\r\n");
        send(body);
    }
}
fn ask(port: u16, path: &str) -> (u16, String) {
    let (head, body) = say(port, &format!("GET {path} HTTP/1.0\r\n\r\n"));
    (head[9..12].parse().unwrap(), body)
}
fn say(port: u16, request: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let time = Some(Duration::from_secs(20));
    stream.set_read_timeout(time).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("an answer");
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.into(), body.into())
}
fn sheet(body: &str) -> String {
    format!(
        "<xsl:stylesheet version='1.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
         <xsl:output omit-xml-declaration='yes'/>\
         <xsl:template match='/'><r>{body}</r></xsl:template></xsl:stylesheet>"
    )
}

#[test]
fn bodies_that_have_to_be_whole() {
    let folder = std::env::temp_dir().join(format!("teapot-whole-{}", std::process::id()));
    for name in ["logs", "docs"] {
        fs::create_dir_all(folder.join(name)).unwrap();
    }
    let put = |name: &str, text: &str| fs::write(folder.join(name), text).unwrap();
    put("logs/access.log", "");
    put("count.xsl", &sheet("<xsl:value-of select='count(//b)'/>"));
    let read = "<xsl:value-of select=\"document('docs/in.xml')/x\"/>,\
                <xsl:value-of select=\"document('out.xml')/x\"/>,\
                <xsl:value-of select=\"document('docs/link.xml')/x\"/>,\
                <xsl:value-of select=\"document('docs/../out.xml')/x\"/>,\
                <xsl:value-of select=\"document('http://127.0.0.1/x')/x\"/>";
    put("read.xsl", &sheet(read));
    let long = "<xsl:for-each select='//c'>".repeat(4) + &"</xsl:for-each>".repeat(4);
    put("long.xsl", &sheet(&long));
    put("many.xml", &format!("<a>{}</a>", "<c/>".repeat(2000)));
    put("404.xml", "<b/>");
    put("docs/in.xml", "<x>inside</x>");
    put("out.xml", "<x>outside</x>");
    std::os::unix::fs::symlink(folder.join("out.xml"), folder.join("docs/link.xml")).unwrap();

    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let back = behind.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in behind.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    // Free again right behind this line.
    let port = { TcpListener::bind("127.0.0.1:0").unwrap().local_addr() };
    let port = port.unwrap().port();
    let shown = folder.display();
    put(
        "nginx.conf",
        &format!(
            "daemon off; master_process off; pid pid; error_log logs/error.log info; events {{}}
            http {{ access_log off; client_body_temp_path b; proxy_temp_path p; fastcgi_temp_path f;
            uwsgi_temp_path u; scgi_temp_path s; server {{ listen 127.0.0.1:{port}; root {shown};
            types {{ text/xml xml; }} xslt_max_size 50k; image_filter_buffer 50k;
            location /plain {{ return 200 here; }}
            location /gif/ {{ proxy_pass http://127.0.0.1:{back}; image_filter size; }}
            location /xml/ {{ proxy_pass http://127.0.0.1:{back}; xslt_stylesheet count.xsl; }}
            location /room/ {{ proxy_pass http://127.0.0.1:{back}; image_filter rotate 90;
                image_filter_max_memory 100k; }}
            location /late/ {{ proxy_pass http://127.0.0.1:{back}; image_filter test;
                image_filter_max_memory 100k; send_timeout 200ms; }}
            location /small/ {{ proxy_pass http://127.0.0.1:{back}; image_filter rotate 90;
                image_filter_max_memory 200; }}
            location /gone/ {{ return 404; error_page 404 /404.xml; }}
            location = /404.xml {{ xslt_stylesheet count.xsl; }}
            location /none/ {{ alias {shown}/; xslt_stylesheet read.xsl; }}
            location /docs/ {{ alias {shown}/; xslt_stylesheet read.xsl; xslt_documents docs; }}
            location /long/ {{ alias {shown}/; xslt_stylesheet long.xsl; xslt_max_time 300ms; }}
            }} }}"
        ),
    );
    let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
        .args([Path::new("-p"), &folder, Path::new("-c")])
        .arg(folder.join("nginx.conf"))
        .stdin(Stdio::null())
        .spawn();
    let server = Server(server.unwrap());
    let begun = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(begun.elapsed() < Duration::from_secs(20), "no start");
        std::thread::sleep(Duration::from_millis(20));
    }

    let size = "{ \"img\" : { \"width\": 7, \"height\": 5, \"type\": \"gif\" } }\r\n";
    let count = "<r>2</r>\n";
    for (path, code, body) in [
        ("/gif/plain", 200, size),
        ("/xml/plain", 200, count),
        ("/xml/cut", 502, ""),
        ("/gif/more", 415, ""),
        ("/xml/more", 500, ""),
        ("/gif/declared", 415, ""),
        ("/xml/declared", 500, ""),
        ("/none/out.xml", 200, "<r>,,,,</r>\n"),
        ("/gone/", 404, "<r>1</r>\n"),
        ("/room/plain", 200, ""),
        ("/small/plain", 415, ""),
        ("/docs/out.xml", 200, "<r>inside,,,,</r>\n"),
    ] {
        let (status, own) = ask(port, path);
        assert_eq!(status, code, "{path}");
        assert!(body.is_empty() || own == body, "{path}: {own}");
    }
    // Of an answer to HEAD there is only the head, and nothing in it is about another body.
    for (path, kind) in [
        ("/gif/plain", "content-type: application/json"),
        ("/room/plain", "content-type: image/gif"),
        ("/xml/plain", ""),
    ] {
        let (head, body) = say(port, &format!("HEAD {path} HTTP/1.0\r\n\r\n"));
        let head = head.to_ascii_lowercase();
        assert!(
            head.contains(" 200 ") && head.contains(kind),
            "{path}: {head}"
        );
        for name in ["content-length", "etag", "accept-ranges"] {
            assert!(!head.contains(name), "{path}: {head}");
        }
        assert_eq!(head.contains("last-modified"), path.starts_with("/room"));
        assert_eq!(head.contains("content-type"), !kind.is_empty());
        assert_eq!(body, "");
    }
    // Nothing can be made of a part, so nobody asks for one.
    let part = "HTTP/1.0\r\nRange: bytes=0-0\r\nIf-Range: \"a\"\r\n\r\n";
    let (head, body) = say(port, &format!("GET /xml/plain {part}"));
    assert!(head.contains(" 200 ") && body == count, "{head}: {body}");
    let begun = Instant::now();
    assert_eq!(ask(port, "/long/many.xml").0, 500);
    assert!(begun.elapsed() < Duration::from_secs(5));
    // Both come slowly, and nobody waits for them.
    let slow = ["/gif/slow", "/xml/slow"].map(|path| {
        std::thread::spawn(move || {
            let begun = Instant::now();
            (ask(port, path), begun.elapsed())
        })
    });
    std::thread::sleep(Duration::from_millis(50));
    let begun = Instant::now();
    assert_eq!(ask(port, "/plain"), (200, "here".into()));
    let other = begun.elapsed();
    let slow = slow.map(|own| own.join().unwrap());
    assert_eq!(slow[0].0, (200, size.into()));
    assert_eq!(slow[1].0, (200, count.into()));
    assert!(slow.iter().all(|(_, time)| other < *time));
    // One without a size may be as large as image_filter_buffer, and there is only room for one.
    let both = |path: &'static str| {
        let all = [0, 1].map(|_| std::thread::spawn(move || ask(port, path).0));
        let mut all = all.map(|own| own.join().unwrap());
        all.sort_unstable();
        all
    };
    assert_eq!(both("/room/unsized"), [200, 200]);
    assert_eq!(both("/late/unsized"), [200, 503]);
    let log = fs::read_to_string(folder.join("logs/error.log")).unwrap();
    assert!(log.contains("it is not below the folder of xslt_documents"));
    assert!(log.contains("more time than is allowed"));
    assert!(log.contains("which is more than image_filter_max_memory"));
    assert!(log.contains("no memory within image_filter_max_memory got free in time"));
    drop(server);
    fs::remove_dir_all(&folder).unwrap();
}
