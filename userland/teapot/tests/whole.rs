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
const FILM: &str = "0123456789";
const DATE: &str = "Mon, 06 Oct 2025 00:00:00 GMT";

/// An application of SCGI that answers with a film, or with an x if it hears of a range.
fn apply(mut stream: TcpStream) {
    let mut size = 0;
    let mut byte = [0];
    while stream.read_exact(&mut byte).is_ok() && byte[0] != b':' {
        size = size * 10 + usize::from(byte[0] - b'0');
    }
    let mut params = vec![0; size + 1];
    stream.read_exact(&mut params).unwrap();
    let hears = params.windows(11).any(|own| own == b"HTTP_RANGE\0");
    let film = if hears { "x" } else { FILM };
    let head = format!("Content-Type: video/mp4\r\nContent-Length: {}", film.len());
    let _ = stream.write_all(format!("{head}\r\nETag: \"a\"\r\n\r\n{film}").as_bytes());
}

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
    let (mut body, kind) = match head.split('/').nth(1) {
        Some("xml") if head.contains("/film") => (FILM.as_bytes(), "video/mp4"),
        Some("off") => (FILM.as_bytes(), "video/mp4"),
        Some("xml") => (XML, "text/xml"),
        _ => (GIF, "image/gif"),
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
        send(format!("ETag: \"a\"\r\nLast-Modified: {DATE}\r\n").as_bytes());
        send(b"Accept-Ranges: bytes\r\n");
        send(length.as_bytes());
    } else if head.contains("/film") {
        send(format!("ETag: \"a\"\r\nLast-Modified: {DATE}\r\n").as_bytes());
        for unit in ["bytes", "none"] {
            if head.contains(&format!("/film-{unit}")) {
                send(format!("Accept-Ranges: {unit}\r\n").as_bytes());
            }
        }
        send(length.as_bytes());
        send(body);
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
    let application = TcpListener::bind("127.0.0.1:0").unwrap();
    let apps = application.local_addr().unwrap().port();
    std::thread::spawn(move || application.incoming().flatten().for_each(apply));
    // The least memory of which three quarters are enough to turn the picture, and that of which a
    // quarter is enough for its file.
    let turn = bu_picture::Change {
        fit: bu_picture::Fit::Any,
        angle: 90,
        sharpen: 0,
        keeps_holes: true,
        is_interlaced: false,
        quality: 1,
        most: 1 << 26,
    };
    let need = bu_picture::need(GIF, &turn);
    let enough = (need..).find(|most| most - most / 4 >= need).unwrap();
    let file = 4 * GIF.len();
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
                image_filter_buffer 50m; image_filter_max_memory {enough}; }}
            location /late/ {{ proxy_pass http://127.0.0.1:{back}; image_filter test;
                image_filter_max_memory 100k; send_timeout 200ms; }}
            location /small/ {{ proxy_pass http://127.0.0.1:{back}; image_filter rotate 90;
                image_filter_max_memory {}; }}
            location /file/ {{ proxy_pass http://127.0.0.1:{back}; image_filter test;
                image_filter_max_memory {file}; }}
            location /less/ {{ proxy_pass http://127.0.0.1:{back}; image_filter test;
                image_filter_max_memory {}; }}
            location /off/ {{ proxy_pass http://127.0.0.1:{back}; proxy_set_header Range '';
                xslt_stylesheet count.xsl; }}
            location /app/ {{ scgi_pass 127.0.0.1:{apps}; xslt_stylesheet count.xsl; }}
            location /gone/ {{ return 404; error_page 404 /404.xml; }}
            location = /404.xml {{ xslt_stylesheet count.xsl; }}
            location /none/ {{ alias {shown}/; xslt_stylesheet read.xsl; }}
            location /docs/ {{ alias {shown}/; xslt_stylesheet read.xsl; xslt_documents docs; }}
            location /long/ {{ alias {shown}/; xslt_stylesheet long.xsl; xslt_max_time 300ms; }}
            }} }}",
            enough - 1,
            file - 1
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
        ("/file/plain", 200, ""),
        ("/less/plain", 415, ""),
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
    // What stays as it is goes out in part all the same, if it is still the one that the client has.
    let gif = String::from_utf8_lossy(&GIF[1..4]);
    for (path, fields, code, body) in [
        ("/xml/film", "Range: bytes=2-4", 206, "234"),
        ("/xml/film-bytes", "Range: bytes=2-4", 206, "234"),
        ("/xml/film-none", "Range: bytes=2-4", 200, FILM),
        (
            "/xml/film",
            "Range: bytes=-3\r\nIf-Range: \"a\"",
            206,
            "789",
        ),
        ("/xml/film", "Range: bytes=-3\r\nIf-Range: \"b\"", 200, FILM),
        (
            "/xml/film",
            &format!("Range: bytes=0-0\r\nIf-Range: {DATE}"),
            206,
            "0",
        ),
        (
            "/xml/film",
            &format!("Range: bytes=0-0\r\nIf-Range: {}", DATE.replace('6', "7")),
            200,
            FILM,
        ),
        ("/xml/film", "Range: bytes=10-", 416, ""),
        ("/xml/film", "Accept: */*", 200, FILM),
        ("/off/film", "Range: bytes=2-4", 200, FILM),
        ("/app/film", "Range: bytes=2-4", 206, "234"),
        (
            "/app/film",
            "Range: bytes=2-4\r\nIf-Range: \"b\"",
            200,
            FILM,
        ),
        ("/file/film", "Range: bytes=1-3", 206, &gif),
        ("/file/film", "Range: bytes=0-0,2-2", 200, ""),
        ("/room/film", "Range: bytes=1-3", 200, ""),
    ] {
        let (head, own) = say(port, &format!("GET {path} HTTP/1.0\r\n{fields}\r\n\r\n"));
        assert!(
            head[9..].starts_with(&code.to_string()),
            "{path} {fields}: {head}"
        );
        assert!(body.is_empty() || own == body, "{path} {fields}: {own}");
        assert_eq!(
            head.contains("Content-Range: bytes "),
            matches!(code, 206 | 416),
            "{head}"
        );
        let count = head.matches("Accept-Ranges").count();
        assert!(
            count <= 1 && (count == 0 || !path.starts_with("/room")),
            "{head}"
        );
    }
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
    // One without a size may be as large as all that there is for files, which leaves room for one.
    // Each of them needs all of the memory for its change, too.
    let all = |path: &'static str, count: usize| {
        let all = (0..count).map(|_| std::thread::spawn(move || ask(port, path).0));
        let all: Vec<_> = all.collect();
        let mut all: Vec<u16> = all.into_iter().map(|own| own.join().unwrap()).collect();
        all.sort_unstable();
        all
    };
    assert_eq!(all("/room/unsized", 2), [200, 200]);
    assert_eq!(all("/room/slow", 6), [200; 6]);
    assert_eq!(all("/late/unsized", 2), [200, 503]);
    let log = fs::read_to_string(folder.join("logs/error.log")).unwrap();
    assert!(log.contains("it is not below the folder of xslt_documents"));
    assert!(log.contains("more time than is allowed"));
    assert!(log.contains("which is more than image_filter_max_memory has for it"));
    assert!(log.contains("no memory within image_filter_max_memory got free in time"));
    drop(server);
    fs::remove_dir_all(&folder).unwrap();
}
