//! httpd on loopback, at a port the kernel picks.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

struct Site {
    dir: PathBuf,
    child: Child,
    address: String,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn script(path: &Path, text: &str) {
    fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Serve `www` in a new directory, which has the file `outside` beside it.
fn site(name: &str, config: &str, fill: impl Fn(&Path)) -> Site {
    let dir = std::env::temp_dir().join(format!("httpd-{name}-{}", std::process::id()));
    let www = dir.join("www");
    fs::create_dir_all(www.join("cgi-bin")).unwrap();
    fs::write(dir.join("outside"), "outside\n").unwrap();
    fs::write(www.join("a.txt"), "hello\n").unwrap();
    fs::write(dir.join("conf"), config).unwrap();
    fill(&www);
    let mut child = Command::new(env!("CARGO_BIN_EXE_httpd"))
        .args(["-f", "-p", "127.0.0.1:0", "-c", "../conf", "-h"])
        .arg(&www)
        .env("HTTP_LEAK", "yes")
        .env("REMOTE_USER", "root")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut errors = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    errors.read_line(&mut line).unwrap();
    let address = line
        .trim()
        .strip_prefix("httpd: listening on ")
        .expect(&line);
    let address = address.to_string();
    std::thread::spawn(move || std::io::copy(&mut errors, &mut std::io::sink()));
    Site {
        dir,
        child,
        address,
    }
}

impl Site {
    fn ask(&self, request: &str) -> String {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }
    fn get(&self, target: &str, fields: &str) -> String {
        self.ask(&format!("GET {target} HTTP/1.1\r\nHost: h\r\n{fields}\r\n"))
    }
    fn status(&self, target: &str, fields: &str) -> String {
        self.get(target, fields).split(' ').nth(1).unwrap().into()
    }
}

fn body(reply: &str) -> &str {
    reply.split_once("\r\n\r\n").unwrap().1
}

#[test]
fn files() {
    let site = site("files", "", |www| {
        fs::create_dir_all(www.join("dir/evil.example")).unwrap();
        fs::write(www.join("dir/index.html"), "index\n").unwrap();
        fs::write(www.join("a.txt.gz"), "packed\n").unwrap();
        symlink("a.txt", www.join("link")).unwrap();
        fs::write(www.join("httpd.conf"), "").unwrap();
        script(&www.join("cgi-bin/x"), "echo source");
        fs::write(www.join("cgi-bin/plain"), "source").unwrap();
    });
    let reply = site.get("/a.txt", "");
    let (head, text) = reply.split_once("\r\n\r\n").unwrap();
    assert_eq!(text, "hello\n");
    let names = head.lines().map(|line| line.split(':').next().unwrap());
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            "HTTP/1.1 200 OK",
            "Date",
            "Connection",
            "Content-type",
            "Accept-Ranges",
            "Last-Modified",
            "ETag",
            "Content-Length"
        ]
    );
    let tag = head
        .lines()
        .find_map(|line| line.strip_prefix("ETag: "))
        .unwrap();
    assert_eq!(
        site.status("/a.txt", &format!("If-None-Match: {tag}\r\n")),
        "304"
    );
    let part = site.get("/a.txt", "Range: bytes=1-3\r\n");
    assert!(part.starts_with("HTTP/1.1 206 ") && part.contains("Content-Range: bytes 1-3/6\r\n"));
    assert_eq!(body(&part), "ell");
    let packed = site.get("/a.txt", "Accept-Encoding: br, gzip\r\n");
    assert!(
        packed.contains("Content-type: text/plain\r\n")
            && packed.contains("Content-Encoding: gzip\r\n")
    );
    assert_eq!(body(&packed), "packed\n");
    assert_eq!(
        body(&site.get("/link", "Accept-Encoding: gzip;q=0\r\n")),
        "hello\n"
    );
    let head = site.ask("HEAD /a.txt HTTP/1.0\r\n\r\n");
    assert!(head.contains("Content-Length: 6\r\n") && body(&head).is_empty());

    assert_eq!(body(&site.get("/dir/", "")), "index\n");
    assert!(site
        .get("/dir?a=b", "")
        .contains("\r\nLocation: /dir/?a=b\r\n"));
    let moved = site.get("//dir//evil.example", "");
    assert!(
        moved.contains("\r\nLocation: /dir/evil.example/\r\n"),
        "{moved}"
    );

    // Nothing outside the root, no program's text, and no configuration.
    for target in [
        "/../outside",
        "/dir/../../outside",
        "/%2e%2e/outside",
        "/cgi-bin/../../outside",
    ] {
        assert_eq!(site.status(target, ""), "400", "{target}");
    }
    for target in [
        "/..%2foutside",
        "/dir/..%2f..%2foutside",
        "/a.txt%00",
        "/a.txt/",
        "/none",
        "/cgi-bin/plain",
        "/cgi-bin/none",
    ] {
        assert_eq!(site.status(target, ""), "404", "{target}");
    }
    for target in ["/httpd.conf", "/dir/../httpd.conf", "/cgi-bin/"] {
        assert_eq!(site.status(target, ""), "403", "{target}");
    }
    assert!(site
        .ask("PUT /a.txt HTTP/1.0\r\nContent-Length: 2\r\n\r\nhi")
        .starts_with("HTTP/1.1 501 "));
    assert_eq!(site.ask(""), "");
}

#[test]
fn access() {
    // The first hash is of "pw", by `openssl passwd -1`. Nothing has the other.
    let hash6 = "$6$abcdefgh$";
    let config = "/priv:joe:pw\n/priv:md:$1$abcdefgh$IQtUouv7y7Q9dRWkQEPCc.\n/priv/deep:ann:x\n/priv/star:joe:*\n";
    let site = site("access", &format!("{config}/priv:bad:{hash6}\n"), |www| {
        for dir in ["priv/deep", "priv/star", "local", "shut", "broken"] {
            fs::create_dir_all(www.join(dir)).unwrap();
            fs::write(www.join(dir).join("s.txt"), "secret\n").unwrap();
        }
        fs::write(www.join("local/httpd.conf"), "/s.txt:kim:k\n").unwrap();
        fs::write(www.join("shut/httpd.conf"), "D:127.0.0.1\n").unwrap();
        // A directory in its place can't be read as rules.
        fs::create_dir(www.join("broken/httpd.conf")).unwrap();
    });
    let with = |target: &str, login: &str| {
        let code = Command::new("sh")
            .args(["-c", "printf %s \"$1\" | base64", "sh", login])
            .output()
            .unwrap()
            .stdout;
        let code = String::from_utf8(code).unwrap();
        site.status(target, &format!("Authorization: Basic {}\r\n", code.trim()))
    };
    let refused = site.get("/priv/deep/../deep/s.txt", "");
    assert!(refused.contains("WWW-Authenticate: Basic realm=\"Web Server Authentication\"\r\n"));
    for (target, login, expected) in [
        ("/priv/deep/s.txt", "ann:x", "200"),
        ("/priv/deep/s.txt", "joe:pw", "401"),
        ("/priv/", "joe:pw", "404"),
        ("/priv/", "md:pw", "404"),
        ("//priv/", "md:PW", "401"),
        ("/PRIV/deep/s.txt", "x:y", "401"),
        ("/priv/", "bad:pw", "401"),
        ("/priv/star/s.txt", "joe:*", "401"),
        ("/local/s.txt", "kim:k", "200"),
        ("/local/s.txt", "joe:pw", "401"),
    ] {
        assert_eq!(with(target, login), expected, "{target} {login}");
    }
    assert_eq!(site.status("/shut/s.txt", ""), "403");
    assert_eq!(site.status("/broken/s.txt", ""), "403");
}

#[test]
fn programs() {
    let site = site("cgi", "*.up:/usr/bin/tr\n*.sh:/bin/sh\n", |www| {
        let cgi = |name: &str, text: &str| script(&www.join("cgi-bin").join(name), text);
        cgi(
            "env",
            "printf 'Content-type: text/plain\\r\\n\\r\\n'; env | sort; pwd; echo \"args $#\"",
        );
        cgi("body", "printf '\\n'; cat");
        cgi(
            "status",
            "printf 'Status: 404 Gone Fishing\\nX-A: b\\n\\nbody\\n'",
        );
        fs::write(
            www.join("page.sh"),
            "printf '\\n'; echo \"$# $QUERY_STRING\"",
        )
        .unwrap();
        fs::write(www.join("-c.sh"), "printf '\\n'; echo ran").unwrap();
    });
    let text = site.get(
        "/cgi-bin/env/a/b?x=$(touch%20pwned);id",
        "X-Foo: q\r\nX_Foo: bad\r\nProxy: bad\r\nCookie: a=1\r\nCookie: b=2\r\n",
    );
    for line in [
        "GATEWAY_INTERFACE=CGI/1.1",
        "HTTP_COOKIE=a=1; b=2",
        "HTTP_HOST=h",
        "HTTP_X_FOO=q",
        "PATH_INFO=/a/b",
        "QUERY_STRING=x=$(touch%20pwned);id",
        "REMOTE_ADDR=127.0.0.1",
        "REQUEST_METHOD=GET",
        "SCRIPT_NAME=/cgi-bin/env",
        "args 0",
    ] {
        assert!(text.lines().any(|found| found == line), "{line} in {text}");
    }
    assert!(text.lines().any(|line| line.ends_with("/www/cgi-bin")));
    for name in ["HTTP_LEAK", "HTTP_PROXY", "REMOTE_USER"] {
        assert!(!text.contains(name), "{name} in {text}");
    }
    let posted = site.ask("POST /cgi-bin/body HTTP/1.0\r\nContent-Length: 3\r\n\r\nabcdef");
    assert_eq!(posted, "HTTP/1.1 200 OK\r\n\nabc");
    assert_eq!(
        site.get("/cgi-bin/status", ""),
        "HTTP/1.1 404 Gone Fishing\r\nX-A: b\n\nbody\n"
    );
    assert_eq!(
        site.get("/page.sh?a+b;c", ""),
        "HTTP/1.1 200 OK\r\n\n0 a+b;c\n"
    );
    assert_eq!(site.get("/-c.sh", ""), "HTTP/1.1 200 OK\r\n\nran\n");
}

#[test]
fn proxy() {
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let to = upstream.local_addr().unwrap();
    let site = site(
        "proxy",
        &format!("P:/px:{to}/base\n/px/shut:joe:pw\n"),
        |_| (),
    );
    let server = std::thread::spawn(move || {
        let mut stream = upstream.accept().unwrap().0;
        let mut request = vec![0; 1024];
        let mut length = 0;
        while !request[..length].ends_with(b"\r\n\r\nabc") {
            let n = stream.read(&mut request[length..]).unwrap();
            assert_ne!(n, 0, "{}", String::from_utf8_lossy(&request[..length]));
            length += n;
        }
        stream
            .write_all(b"HTTP/1.0 200 OK\r\n\r\nfrom upstream\n")
            .unwrap();
        String::from_utf8(request[..length].to_vec()).unwrap()
    });
    let reply = site.ask("POST /px/./z?q HTTP/1.1\r\nHost: h\r\nConnection: keep-alive\r\nContent-Length: 3\r\n\r\nabc");
    assert_eq!(reply, "HTTP/1.0 200 OK\r\n\r\nfrom upstream\n");
    assert_eq!(
        server.join().unwrap(),
        "POST /base/z?q HTTP/1.0\r\nHost: h\r\nContent-Length: 3\r\n\r\nabc"
    );
    assert_eq!(site.status("/px/shut/x", ""), "401");
    assert_eq!(site.status("/px/z", ""), "502");
}
