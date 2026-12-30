//! A small HTTP site for the option cases of curl and wget. `/echo` answers
//! with the request itself, so a golden records what the reference sent. The
//! site serves until the driver ends the case with an empty connection.
use super::{check, TIME};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

struct Request {
    verb: String,
    target: String,
    version: String,
    fields: Vec<String>,
    body: Vec<u8>,
}
impl Request {
    /// None for a connection that closes without a request.
    fn read(stream: &TcpStream) -> io::Result<Option<Self>> {
        let mut input = BufReader::new(stream).take(65536);
        let mut lines = Vec::new();
        loop {
            let mut line = Vec::new();
            if input.read_until(b'\n', &mut line)? == 0 && lines.is_empty() {
                return Ok(None);
            }
            check(line.ends_with(b"\r\n"))?;
            line.truncate(line.len() - 2);
            if line.is_empty() {
                break;
            }
            lines.push(String::from_utf8(line).map_err(io::Error::other)?);
        }
        // The line that --haproxy-protocol sends first stands with the fields,
        // without its ports, which change.
        let proxied = lines[0].starts_with("PROXY ").then(|| {
            let line = lines.remove(0);
            line.split(' ').take(4).collect::<Vec<_>>().join(" ")
        });
        check(!lines.is_empty())?;
        let first = lines.remove(0);
        lines.extend(proxied);
        let mut words = first.split(' ').map(str::to_owned);
        let (Some(verb), Some(target), Some(version), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(io::Error::other("malformed request line"));
        };
        let mut request = Self {
            verb,
            target,
            version,
            fields: lines,
            body: Vec::new(),
        };
        if request.field("expect").is_some() {
            let mut stream = stream;
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        if request.field("transfer-encoding") == Some("chunked") {
            loop {
                let mut size = String::new();
                input.read_line(&mut size)?;
                let size = usize::from_str_radix(size.trim(), 16).map_err(io::Error::other)?;
                let start = request.body.len();
                request.body.resize(start + size + 2, 0);
                input.read_exact(&mut request.body[start..])?;
                check(request.body.ends_with(b"\r\n"))?;
                request.body.truncate(start + size);
                if size == 0 {
                    return Ok(Some(request));
                }
            }
        }
        let length = request.field("content-length").map(str::parse);
        let length = length.transpose().map_err(io::Error::other)?.unwrap_or(0);
        request.body = vec![0; length];
        input.read_exact(&mut request.body)?;
        Ok(Some(request))
    }
    fn field(&self, name: &str) -> Option<&str> {
        self.fields.iter().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
    /// The request line, the fields in order, and the body. It leaves out
    /// what only says which client this is and how it frames connections, and
    /// a form's random boundary reads BOUNDARY.
    fn echo(&self) -> Vec<u8> {
        let mut fields: Vec<_> = self
            .fields
            .iter()
            .filter(|line| {
                let line = line.to_ascii_lowercase();
                let own = ["user-agent: curl/", "user-agent: wget", "accept: */*"];
                let framing = ["connection:", "proxy-connection:", "accept-encoding:"];
                !own.iter().chain(&framing).any(|s| line.starts_with(s))
            })
            .cloned()
            .collect();
        fields.sort();
        let head = format!("{} {} {}\n", self.verb, self.target, self.version);
        let text = [
            head.as_bytes(),
            fields.join("\n").as_bytes(),
            b"\n\n",
            &self.body,
        ]
        .concat();
        let boundary = self
            .field("content-type")
            .and_then(|v| v.split_once("boundary="));
        match boundary {
            Some((_, boundary)) => replace(&text, boundary.as_bytes(), b"BOUNDARY"),
            None => text,
        }
    }
}
fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(&byte) = rest.first() {
        if let Some(tail) = rest.strip_prefix(from).filter(|_| !from.is_empty()) {
            out.extend(to);
            rest = tail;
        } else {
            out.push(byte);
            rest = &rest[1..];
        }
    }
    out
}

/// "compressed" and a newline, in a gzip member (RFC 1952).
const PACKED: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\x03\x4b\xce\xcf\x2d\x28\x4a\x2d\x2e\x4e\x4d\xe1\x02\x00\xbb\x6d\x4f\xc8\x0b\x00\x00\x00";

/// The same as brotli (RFC 7932), as zstd (RFC 8878), and as brotli in gzip.
const BROTLI: &[u8] = b"\xa0\x00\x10compressed\n\x03";
const ZSTD: &[u8] = b"\x28\xb5\x2f\xfd\x20\x0b\x59\x00\x00compressed\n";
const BOTH: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\x13\x5b\xc0\x20\x90\x9c\x9f\x5b\x50\x94\x5a\x5c\x9c\x9a\xc2\xc5\x0c\x00\x29\x36\x33\xc9\x0f\x00\x00\x00";

/// The site that the recursive wget cases walk.
fn page(path: &str, port: u16) -> Option<(&'static str, String)> {
    let (kind, text) = match path {
        "/site/" => (
            "text/html",
            "<html><head><link rel=\"stylesheet\" href=\"style.css\"></head>\n\
             <body><img src='pic.png'>\n\
             <a href=\"page?n=1&amp;m=2\">page</a> <a href=\"sub/deep.html#part\">deep</a>\n\
             <a href=notes.txt>notes</a> <a href=\"/other/top.html\">top</a>\n\
             <a href=\"http://localhost:PORT/site/far.html\">far</a></body></html>\n",
        ),
        "/site/page?n=1&m=2" => ("text/html", "<a href=\"./\">home</a>\n"),
        "/site/sub/deep.html" => (
            "text/html",
            "<a href=\"leaf.html\">leaf</a> <a href=\"../pic.png\">pic</a>\n",
        ),
        "/site/sub/leaf.html" => ("text/html", "leaf\n"),
        // What it needs is above it, and so is a page that it only names.
        "/site/sub/needs.html" => (
            "text/html",
            "<link rel=\"manifest\" href=\"../notes.txt\"><img src=\" ../pic.png \">\n\
             <a href=\" leaf.html\">leaf</a> <a href=\"../far.html\">far</a>\n",
        ),
        "/site/far.html" => ("text/html", "far\n"),
        "/site/closed.html" => (
            "text/html",
            "<meta name=robots content=\"noarchive, nofollow\"><a href=notes.txt>notes</a>\n",
        ),
        "/site/odd.html" => (
            "text/html",
            "<a href=\"/files/q?a=1;b=2\">1</a> <a href=\"/files/50%\">2</a>\n\
             <a href=\"/files/it's(a)\">3</a>\n",
        ),
        "/site/forms.html" => (
            "text/html",
            "<base href=/site/><meta http-equiv=refresh content='09;url=notes.txt'>\n\
             <a href=\"#top\">top</a> <a href=\"\">same</a> <a href=>none</a>\n\
             <form action=notes.txt></form> <form method=post action=\"far.html?a=1#b\"></form>\n",
        ),
        // The first link leads to the second.
        "/site/moved.html" => (
            "text/html",
            "<a href=\"/old\">1</a> <a href=\"/files/new.txt\">2</a>\n",
        ),
        "/site/notes.txt" => ("text/plain", "notes\n"),
        "/site/style.css" => ("text/css", "body { background: url(back.png) }\n"),
        "/site/pic.png" => ("image/png", "pic\n"),
        "/site/back.png" => ("image/png", "back\n"),
        "/other/top.html" => ("text/html", "top\n"),
        _ => return None,
    };
    Some((kind, text.replace("PORT", &port.to_string())))
}

const DIGITS: &[u8] = b"0123456789";

/// The status, the fields of the reply, and the body.
type Reply = (&'static str, String, Vec<u8>);

fn reply(request: &Request, port: u16) -> Reply {
    let plain = |body: &[u8]| ("200 OK", "Content-Type: text/plain\r\n".into(), body.into());
    let found = |to: &str| {
        (
            "302 Found",
            format!("Location: {to}\r\n"),
            b"moved\n".into(),
        )
    };
    let target = request.target.as_str();
    if let Some(name) = target.strip_prefix("/files/") {
        return plain(format!("{name}\n").as_bytes());
    }
    if let Some(status) = target.strip_prefix("/to/") {
        let status = match status {
            "300" => "300 Multiple Choices",
            "301" => "301 Moved Permanently",
            "303" => "303 See Other",
            "307" => "307 Temporary Redirect",
            "308" => "308 Permanent Redirect",
            _ => "302 Found",
        };
        return (status, "Location: /echo\r\n".into(), b"moved\n".into());
    }
    if let Some(place) = target.strip_prefix("/toward/") {
        let place = bu_http::url::decode(place.as_bytes());
        return found(&String::from_utf8_lossy(&place));
    }
    if let Some((kind, text)) = page(target, port) {
        return ("200 OK", format!("Content-Type: {kind}\r\n"), text.into());
    }
    if let Some(coding) = target.strip_prefix("/packed/") {
        let named = |name| coding.to_ascii_lowercase().contains(name);
        let body = match () {
            () if named("br,gzip") => BOTH,
            () if named("br") => BROTLI,
            () if named("zstd") => ZSTD,
            () => PACKED,
        };
        let fields = format!("Content-Type: text/plain\r\nContent-Encoding: {coding}\r\n");
        return ("200 OK", fields, body.into());
    }
    match target {
        // The last bits of the checksum are wrong.
        "/packed-wrong" => {
            let mut body = PACKED.to_vec();
            body[PACKED.len() - 5] ^= 1;
            let fields = "Content-Type: text/plain\r\nContent-Encoding: gzip\r\n";
            ("200 OK", fields.into(), body)
        }
        // What the client offers, in the order in which it does.
        "/offers" => {
            let mut fields = request.fields.clone();
            fields.retain(|line| {
                let name = line.split(':').next().unwrap_or_default();
                ["accept-encoding", "te", "connection"].contains(&&name.to_ascii_lowercase()[..])
            });
            plain((fields.join("\n") + "\n").as_bytes())
        }
        "/packed-more" => (
            "200 OK",
            "Content-Type: text/plain\r\nContent-Encoding: br\r\n".into(),
            [BROTLI, b"more"].concat(),
        ),
        "/hop" => found("/echo"),
        "/old" => found("/files/new.txt"),
        "/far" => found(&format!("http://localhost:{port}/echo")),
        "/login" => {
            let (status, fields, body) = found("/echo");
            let cookies = "Set-Cookie: visit=7; Path=/; HttpOnly\r\n\
                           Set-Cookie: user=ann; Path=/\r\n\
                           Set-Cookie: other=no; Path=/elsewhere\r\n";
            (status, fields + cookies, body)
        }
        // Cookies whose order in a request is the client's, and two that are not
        // for this server to set.
        "/jar" => {
            let (status, fields, body) = found("/echo");
            let names = ["z=1", "a=2", "B=3", "aa=4", "a=5"];
            let mut cookies = String::new();
            for name in names {
                cookies += &format!("Set-Cookie: {name}\r\n");
            }
            let alien = "Set-Cookie: c=1; Domain=.Example.com\r\nSet-Cookie: d=1; Domain=1\r\n";
            (status, fields + &cookies + alien, body)
        }
        "/auth" if request.field("authorization").is_none() => (
            "401 Unauthorized",
            "WWW-Authenticate: Basic realm=\"r\"\r\n".into(),
            b"denied\n".into(),
        ),
        "/named" => (
            "200 OK",
            "Content-Disposition: attachment; filename=\"given.txt\"\r\n".into(),
            b"named\n".into(),
        ),
        // Its link is in the encoding that the reply names.
        "/letters" => (
            "200 OK",
            "Content-Type: text/html; charset=ISO-8859-1\r\n".into(),
            b"<a href=\"files/caf\xe9\">coffee</a>\n".into(),
        ),
        // The second byte of its first character is the one of a backslash.
        "/japanese" => (
            "200 OK",
            "Content-Type: text/html; charset=Shift_JIS\r\n".into(),
            b"<a href=\"files/\x95\x5c\">table</a>\n".into(),
        ),
        "/japanese-meta" => (
            "200 OK",
            "Content-Type: text/html\r\n".into(),
            b"<meta http-equiv=content-type content=\"text/html; charset=EUC-JP\">\n\
            <a href=\"files/\xb4\xc1\xbb\xfa\">letters</a>\n"
                .into(),
        ),
        // Places with names in the letters of the page.
        "/japanese-places" => (
            "200 OK",
            "Content-Type: text/html; charset=Shift_JIS\r\n".into(),
            b"<a name=\"\x95\x5c\">table</a>\n<a href=\"#\x95\x5c\">here</a>\n\
            <a href=\"other#\x82\xa0&amp;&#233;\">there</a>\n"
                .into(),
        ),
        // A page that no field names as one.
        "/untyped" => ("200 OK", String::new(), b"<a href=/files/x>x</a>\n".into()),
        "/dated" => {
            let since = request.field("if-modified-since").unwrap_or("none");
            let fields = "Last-Modified: Fri, 02 Jan 2026 03:04:05 GMT\r\n";
            ("200 OK", fields.into(), format!("since {since}\n").into())
        }
        "/digits" => {
            let span = request
                .field("range")
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.split_once('-'));
            let Some((start, end)) = span else {
                return plain(DIGITS);
            };
            let start = start.parse().unwrap_or(0).min(DIGITS.len() - 1);
            let end = end.parse().unwrap_or(DIGITS.len() - 1).max(start);
            let fields = format!("Content-Range: bytes {start}-{end}/{}\r\n", DIGITS.len());
            ("206 Partial Content", fields, DIGITS[start..=end].into())
        }
        "/packed" | "/packed.gz" => (
            "200 OK",
            "Content-Type: text/plain\r\nContent-Encoding: gzip\r\n".into(),
            PACKED.into(),
        ),
        "/busy" => ("503 Service Unavailable", String::new(), b"busy\n".into()),
        "/tag" => {
            let fields = "ETag: \"v2\"\r\n".into();
            match request.field("if-none-match") {
                Some("\"v2\"") => ("304 Not Modified", fields, Vec::new()),
                tag => {
                    let text = format!("tag {}\n", tag.unwrap_or("none"));
                    ("200 OK", fields, text.into())
                }
            }
        }
        "/long" => ("200 OK", String::new(), vec![b'x'; 100_000]),
        // Nothing is behind the end, but the page about that is long.
        "/past" => (
            "416 Range Not Satisfiable",
            "Content-Range: bytes */4\r\n".into(),
            vec![b'x'; 100_000],
        ),
        "/fields" => (
            "200 OK",
            "Content-Type: text/plain; charset=utf-8\r\nX-Two: one\r\nx-two: \"2\"\r\n".into(),
            b"fields\n".into(),
        ),
        "http://locked.test/" => match request.field("proxy-authorization") {
            None => (
                "407 Proxy Authentication Required",
                "Proxy-Authenticate: Basic realm=\"r\"\r\n\
                 Proxy-Authenticate: Digest realm=\"r\", qop=\"auth\", nonce=\"n\"\r\n"
                    .into(),
                b"denied\n".into(),
            ),
            // A digest has a random part, so a golden shows only its kind.
            Some(login) => {
                let kind = login.split(' ').next().unwrap_or_default();
                let whole = login.contains("uri=\"http://locked.test/\"");
                plain(format!("{kind}, whole target: {whole}\n").as_bytes())
            }
        },
        // A proxy request holds a whole URL or, for CONNECT, a host.
        _ if target.starts_with("/echo") || !target.starts_with('/') || target == "/auth" => {
            plain(&request.echo())
        }
        _ => ("404 Not Found", String::new(), b"gone\n".into()),
    }
}

pub(super) fn serve(stream: TcpStream, listener: TcpListener, port: u16) -> io::Result<()> {
    let mut next = Some(stream);
    let mut flaky = 0;
    loop {
        let mut stream = match next.take() {
            Some(stream) => stream,
            None => listener.accept()?.0,
        };
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(TIME))?;
        stream.set_write_timeout(Some(TIME))?;
        let Some(mut request) = Request::read(&stream)? else {
            return Ok(());
        };
        if request.target == "/flaky" {
            // No reply, then a server error, then an answer.
            flaky += 1;
            request.target = match flaky {
                1 => continue,
                2 => "/busy".into(),
                _ => "/files/flaky".into(),
            };
        }
        // Replies that no HTTP server should send.
        let many;
        let odd: &[u8] = match &request.target[..] {
            "/bare" => b"no header at all\n",
            "/short" => b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort",
            "/past-short" => {
                b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */4\r\n\
                  Content-Length: 10\r\n\r\nshort"
            }
            "/wrong-length" => b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nmore than three\n",
            "/careless" => {
                b"HTTP/1.1 200 OK\nX-Long: one\n two\nX y: 1\nContent-Length: 9\n\ncareless\n"
            }
            "/coded" => {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: X-End\r\n\r\n\
                  5\r\nchunk\r\n1\r\n\n\r\n0\r\nX-End: yes\r\n\r\n"
            }
            "/coded/huge" => {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFF\r\nx"
            }
            "/coded/trailers" => {
                let trailers = "A: b\r\n".repeat(5001);
                many = format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n{trailers}\r\n"
                );
                many.as_bytes()
            }
            "/version-2" => b"HTTP/2.0  200\r\nContent-Length: 4\r\n\r\ntwo\n",
            "/coded/br" => {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: br, chunked\r\n\r\n\
                  f\r\n\xa0\x00\x10compressed\n\x03\r\n0\r\n\r\n"
            }
            "/coded/closed" => {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: br\r\n\r\n\xa0\x00\x10compressed\n\x03"
            }
            "/coded/late" => {
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked, br\r\n\r\n\
                  f\r\n\xa0\x00\x10compressed\n\x03\r\n0\r\n\r\n"
            }
            _ => b"",
        };
        if !odd.is_empty() {
            let _ = stream.write_all(odd);
            continue;
        }
        // The first reply to these breaks off. The next one has the part that
        // the client asks for, or the whole file again.
        let cut = matches!(&request.target[..], "/cut" | "/cut-whole");
        if cut {
            flaky += 1;
            if request.target == "/cut-whole" {
                request.fields.clear();
            }
            request.target = "/digits".into();
        }
        let (status, fields, body) = reply(&request, port);
        let head = format!(
            "HTTP/1.1 {status}\r\n{fields}Connection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        // The reference tells another story when the reply is there before it
        // is done with the request, which happens once in several runs.
        thread::sleep(Duration::from_millis(2));
        // A client that has what it needs can close first.
        let _ = stream.write_all(head.as_bytes()).and_then(|()| {
            let body: &[u8] = match () {
                () if request.verb == "HEAD" => b"",
                () if cut && flaky == 1 => &body[..4],
                () => &body,
            };
            stream.write_all(body)
        });
    }
}
