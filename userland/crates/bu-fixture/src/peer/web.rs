//! A web server that tells how each request reached it: over which
//! connection, through which proxy, and with which TLS and HTTP. It plays the
//! proxies too, one after another on the same connection, and serves until a
//! connection brings nothing.
use super::{check, TIME};
use bu_http::h2::{self, hpack, Frame};
use bu_tls::{
    fixture::{self, Local, Staple},
    Version,
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream},
    thread,
};

trait Stream: Local {
    /// Write all parts at once, with a TLS record for each.
    fn write_parts(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        self.write_all(&parts.concat())
    }
}
impl Stream for TcpStream {}
impl Stream for fixture::Server<Start> {
    fn write_parts(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        self.write_records(parts)
    }
}

/// A stream whose next bytes tell what it carries.
struct Start {
    held: Vec<u8>,
    rest: Box<dyn Stream>,
}
impl Start {
    fn new(rest: impl Stream + 'static) -> Self {
        Self {
            held: Vec::new(),
            rest: Box::new(rest),
        }
    }
    /// The next bytes, or all there are before the end.
    fn peek(&mut self, count: usize) -> io::Result<&[u8]> {
        let mut byte = [0];
        while self.held.len() < count && self.rest.read(&mut byte)? > 0 {
            self.held.push(byte[0]);
        }
        Ok(&self.held)
    }
}
impl Read for Start {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.held.is_empty() {
            return self.rest.read(buf);
        }
        let n = buf.len().min(self.held.len());
        buf[..n].copy_from_slice(&self.held[..n]);
        self.held.drain(..n);
        Ok(n)
    }
}
impl Write for Start {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.rest.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.rest.flush()
    }
}
impl Local for Start {
    fn local(&self) -> io::Result<bool> {
        self.rest.local()
    }
}
impl Stream for Start {
    fn write_parts(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        self.rest.write_parts(parts)
    }
}

/// The tunnel that one stream of HTTP/2 is.
struct Tunnel {
    stream: Start,
    id: u32,
    pending: io::Cursor<Vec<u8>>,
}
impl Read for Tunnel {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pending.position() as usize == self.pending.get_ref().len() {
            let next = Frame::read(&mut self.stream)?;
            match next.kind {
                h2::DATA if next.stream == self.id => {
                    self.pending = io::Cursor::new(next.content()?.to_vec());
                    if next.flags & h2::END != 0 {
                        break;
                    }
                }
                h2::RST_STREAM => return Ok(0),
                h2::SETTINGS if next.flags & 1 == 0 => settle(&mut self.stream)?,
                _ => {}
            }
        }
        self.pending.read(buf)
    }
}
impl Write for Tunnel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(16384);
        let mut out = Vec::new();
        h2::frame(&mut out, h2::DATA, 0, self.id, &data[..n]);
        self.stream.write_all(&out).map(|()| n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
impl Local for Tunnel {
    fn local(&self) -> io::Result<bool> {
        self.stream.local()
    }
}
impl Stream for Tunnel {}
/// Agree to the settings of a client over HTTP/2.
fn settle(stream: &mut impl Write) -> io::Result<()> {
    let mut answer = Vec::new();
    h2::frame(&mut answer, h2::SETTINGS, 1, 0, &[]);
    stream.write_all(&answer)
}

/// How a connection got here, and the requests that it brought.
struct Way {
    text: String,
    requests: usize,
}
struct Request {
    verb: String,
    target: String,
    /// The first line and the fields, without what names the client.
    text: String,
    length: usize,
    upgrade: bool,
}
impl Request {
    fn new(first: String, fields: impl Iterator<Item = (String, String)>) -> io::Result<Self> {
        let mut words = first.split(' ').map(str::to_owned);
        let verb = words.next().unwrap_or_default();
        let target = words.next().unwrap_or_default();
        let mut request = Self {
            verb,
            target,
            text: first + "\n",
            length: 0,
            upgrade: false,
        };
        for (name, value) in fields {
            let value = match &name.to_ascii_lowercase()[..] {
                "user-agent" => continue,
                "content-length" => {
                    request.length = value.parse().map_err(io::Error::other)?;
                    value
                }
                "upgrade" => {
                    request.upgrade = true;
                    value
                }
                // Each client has its own limits.
                "http2-settings" => "SETTINGS".into(),
                _ => value,
            };
            request.text += &format!("{name}: {value}\n");
        }
        Ok(request)
    }
}

pub(super) fn serve(first: TcpStream, listener: TcpListener, port: u16) -> io::Result<()> {
    let newest = if port == 49434 {
        Version::Tls12
    } else {
        Version::Tls13
    };
    thread::scope(|scope| {
        let mut next = Some(first);
        for connection in 1.. {
            let stream = match next.take() {
                Some(stream) => stream,
                None => listener.accept()?.0,
            };
            stream.set_read_timeout(Some(TIME))?;
            stream.set_write_timeout(Some(TIME))?;
            if stream.peek(&mut [0])? == 0 {
                break;
            }
            let way = Way {
                text: format!("connection {connection}"),
                requests: 0,
            };
            // Each connection has other news about the certificate.
            let staples = [
                Some(Staple::Revoked),
                Some(Staple::Unknown),
                Some(Staple::Later),
                Some(Staple::Other),
                Some(Staple::Stale),
                Some(Staple::Forged),
                Some(Staple::Broken),
                None,
            ];
            let mut site = fixture::Site::default();
            site.newest = newest;
            site.protocols = &[b"h2", b"http/1.1"];
            site.asks = true;
            let staple = staples.get(connection - 1).copied();
            site.staple = staple.unwrap_or(Some(Staple::Good));
            // A client that has what it needs can leave at any time.
            scope.spawn(move || drop(talk(Start::new(stream), way, site)));
        }
        Ok(())
    })
}

fn byte(stream: &mut impl Read) -> io::Result<u8> {
    let mut byte = [0];
    stream.read_exact(&mut byte).map(|()| byte[0])
}
fn bytes(stream: &mut impl Read, count: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; count];
    stream.read_exact(&mut bytes).map(|()| bytes)
}
fn text(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(io::Error::other)
}

/// The first byte tells what a client speaks. After a proxy's part, the
/// connection goes on as one to the server.
fn talk(mut stream: Start, mut way: Way, site: fixture::Site) -> io::Result<()> {
    loop {
        let Some(first) = stream.peek(1)?.first().copied() else {
            return Ok(());
        };
        match first {
            4 => four(&mut stream, &mut way)?,
            5 => five(&mut stream, &mut way)?,
            22 => {
                let mut tls = fixture::accept(stream, &site)?;
                let two = tls.protocol.as_deref() == Some(b"h2");
                let agreed = tls.protocol.take().map(text).transpose()?;
                let version = if tls.version == Version::Tls12 { 2 } else { 3 };
                let agreed = agreed.unwrap_or("none".into());
                way.text += &format!(", TLS 1.{version}, ALPN {agreed}");
                if tls.known {
                    way.text += ", certificate shown";
                }
                if two {
                    return two_requests(Start::new(tls), way, None, site);
                }
                loop {
                    match one(&mut tls, &mut way)? {
                        Next::Request => {}
                        Next::Tunnel => return talk(Start::new(tls), way, site),
                        Next::Two(reply) => {
                            return two_requests(Start::new(tls), way, Some(reply), site)
                        }
                        Next::End => return tls.close(),
                    }
                }
            }
            b'P' if stream.peek(3)? == b"PRI" => {
                return two_requests(stream, way, None, site);
            }
            _ => match one(&mut stream, &mut way)? {
                Next::Request | Next::Tunnel => {}
                Next::Two(reply) => return two_requests(stream, way, Some(reply), site),
                Next::End => return Ok(()),
            },
        }
    }
}
/// What follows a request over HTTP/1.1.
enum Next {
    End,
    Request,
    Tunnel,
    /// HTTP/2, with this reply first.
    Two(Reply),
}

/// SOCKS 4 and 4a.
fn four(stream: &mut Start, way: &mut Way) -> io::Result<()> {
    let ask = bytes(stream, 8)?;
    check(ask[1] == 1)?;
    let word = |stream: &mut Start| -> io::Result<String> {
        let mut word = Vec::new();
        loop {
            match byte(stream)? {
                0 => return text(word),
                byte => word.push(byte),
            }
        }
    };
    let user = word(stream)?;
    let place = if ask[4..7] == [0; 3] {
        format!("name {}", word(stream)?)
    } else {
        format!("address {}", Ipv4Addr::new(ask[4], ask[5], ask[6], ask[7]))
    };
    let port = u16::from_be_bytes([ask[2], ask[3]]);
    way.text += &format!(", SOCKS 4 to {place} port {port} for \"{user}\"");
    stream.write_all(&[0, 90, 0, 0, 0, 0, 0, 0])
}
/// SOCKS 5, which takes a login if the client has one to give.
fn five(stream: &mut Start, way: &mut Way) -> io::Result<()> {
    let count = bytes(stream, 2)?[1];
    let methods = bytes(stream, count.into())?;
    let login = methods.contains(&2);
    check(login || methods.contains(&0))?;
    stream.write_all(&[5, if login { 2 } else { 0 }])?;
    let word = |stream: &mut Start| -> io::Result<String> {
        let count = byte(stream)?;
        text(bytes(stream, count.into())?)
    };
    let mut user = String::from("no one");
    if login {
        check(byte(stream)? == 1)?;
        user = word(stream)?;
        user = format!("\"{user}\" with \"{}\"", word(stream)?);
        stream.write_all(&[1, 0])?;
    }
    let ask = bytes(stream, 4)?;
    check(ask[..3] == [5, 1, 0])?;
    let place = match ask[3] {
        1 => {
            let ip: [u8; 4] = bytes(stream, 4)?.try_into().unwrap();
            format!("address {}", Ipv4Addr::from(ip))
        }
        3 => format!("name {}", word(stream)?),
        _ => {
            let ip: [u8; 16] = bytes(stream, 16)?.try_into().unwrap();
            format!("address {}", Ipv6Addr::from(ip))
        }
    };
    let port = u16::from_be_bytes([byte(stream)?, byte(stream)?]);
    way.text += &format!(", SOCKS 5 to {place} port {port} for {user}");
    stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
}

struct Reply {
    status: u16,
    location: &'static str,
    body: String,
    /// End the connection after the reply.
    last: bool,
    /// Over HTTP/2, reset the stream after the body instead of its end.
    cut: bool,
}
/// None ends the connection without a reply.
fn reply(request: &Request, way: &mut Way, body: Vec<u8>) -> io::Result<Option<Reply>> {
    way.requests += 1;
    let mut reply = Reply {
        status: 200,
        location: "",
        body: format!(
            "{}, request {}\n{}\n{}",
            way.text,
            way.requests,
            request.text,
            text(body)?
        ),
        last: request.target == "/last",
        cut: request.target == "/cut",
    };
    match &request.target[..] {
        // Some servers give up on a connection just when it is used again.
        "/lost" if way.requests > 1 => return Ok(None),
        "/hop" => {
            (reply.status, reply.location) = (302, "/end");
            reply.body = "moved\n".into();
        }
        _ => {}
    }
    Ok(Some(reply))
}

/// Answer one request over HTTP/1.1.
fn one<S: Stream>(stream: &mut S, way: &mut Way) -> io::Result<Next> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut next = [0];
        if stream.read(&mut next)? == 0 {
            return check(head.is_empty()).map(|()| Next::End);
        }
        head.push(next[0]);
        check(head.len() < 65536)?;
    }
    let head = text(head)?;
    let mut lines = head.trim_end().split("\r\n").map(str::to_owned);
    let first = lines.next().unwrap_or_default();
    let pairs = lines.map(|line| {
        let (name, value) = line.split_once(": ").unwrap_or((&line, ""));
        (name.to_owned(), value.to_owned())
    });
    let request = Request::new(first, pairs)?;
    let body = bytes(stream, request.length)?;
    if request.verb == "CONNECT" {
        let mut fields = request.text.trim_end().replace('\n', ", ");
        // The digest has a random part, so only its kind stands in a golden.
        let login = fields.find("Proxy-Authorization: Digest ");
        if request.target.starts_with("locked.") && login.is_none() {
            stream.write_all(
                b"HTTP/1.1 407 Reply\r\nProxy-Authenticate: Digest realm=\"r\", \
                  qop=\"auth\", nonce=\"n\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )?;
            return Ok(Next::End);
        }
        if let Some(at) = login {
            fields.truncate(at + "Proxy-Authorization: Digest".len());
        }
        way.text += &format!(", tunnel by {fields}");
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
        return Ok(Next::Tunnel);
    }
    let Some(reply) = reply(&request, way, body)? else {
        return Ok(Next::End);
    };
    if request.upgrade {
        stream.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: h2c\r\n\r\n",
        )?;
        return Ok(Next::Two(reply));
    }
    let mut out = format!("HTTP/1.1 {} Reply\r\n", reply.status);
    if !reply.location.is_empty() {
        out += &format!("Location: {}\r\n", reply.location);
    }
    if reply.last {
        out += "Connection: close\r\n";
    }
    out += &format!("Content-Length: {}\r\n\r\n", reply.body.len());
    if request.verb != "HEAD" {
        out += &reply.body;
    }
    // A reply that no one asked for must not answer the next request.
    let more = b"HTTP/1.1 200 Reply\r\nContent-Length: 6\r\n\r\nforged";
    let parts = [out.as_bytes(), more];
    let count = if request.target == "/extra" { 2 } else { 1 };
    stream.write_parts(&parts[..count])?;
    Ok(if reply.last { Next::End } else { Next::Request })
}

/// Answer requests over HTTP/2 until the client leaves. `waiting` is for the
/// request that asked for the change.
fn two_requests(
    mut stream: Start,
    mut way: Way,
    waiting: Option<Reply>,
    site: fixture::Site,
) -> io::Result<()> {
    let start = bytes(&mut stream, h2::PREFACE.len())?;
    check(start == h2::PREFACE)?;
    let mut decoder = hpack::Decoder::default();
    let send = |stream: &mut Start, id: u32, reply: Reply, bare: bool| {
        let mut block = Vec::new();
        hpack::encode(&mut block, b":status", reply.status.to_string().as_bytes());
        if !reply.location.is_empty() {
            hpack::encode(&mut block, b"location", reply.location.as_bytes());
        }
        let length = reply.body.len().to_string();
        hpack::encode(&mut block, b"content-length", length.as_bytes());
        let mut out = Vec::new();
        h2::headers(&mut out, id, &block, bare);
        if !bare {
            let end = if reply.cut { 0 } else { h2::END };
            h2::frame(&mut out, h2::DATA, end, id, reply.body.as_bytes());
        }
        if reply.cut {
            // INTERNAL_ERROR (RFC 9113 section 7).
            h2::frame(&mut out, h2::RST_STREAM, 0, id, &[0, 0, 0, 2]);
        }
        stream.write_all(&out).and_then(|()| stream.flush())
    };
    let mut opening = Vec::new();
    h2::frame(&mut opening, h2::SETTINGS, 0, 0, &[]);
    stream.write_all(&opening)?;
    if let Some(reply) = waiting {
        send(&mut stream, 1, reply, false)?;
    }
    let mut open: Option<(u32, Request, Vec<u8>)> = None;
    loop {
        let next = Frame::read(&mut stream)?;
        let mut ended = next.flags & h2::END != 0;
        match next.kind {
            h2::SETTINGS if next.flags & 1 == 0 => {
                settle(&mut stream)?;
                continue;
            }
            h2::HEADERS => {
                let block = h2::block(&mut stream, &next)?;
                let fields = decoder.decode(&block)?;
                let own = |name: &str| {
                    let field = fields.iter().find(|(n, _)| n == name.as_bytes());
                    field.map(|(_, value)| value.clone())
                };
                let verb = text(own(":method").unwrap_or_default())?;
                if verb == "CONNECT" {
                    let place = text(own(":authority").unwrap_or_default())?;
                    way.text += &format!(", tunnel by HTTP/2 to {place}");
                    let mut block = Vec::new();
                    let status: &[u8] = match place.starts_with("refused.") {
                        true => b"403",
                        false => b"200",
                    };
                    hpack::encode(&mut block, b":status", status);
                    let mut out = Vec::new();
                    h2::headers(&mut out, next.stream, &block, status == b"403");
                    stream.write_all(&out)?;
                    if status == b"403" {
                        continue;
                    }
                    let tunnel = Tunnel {
                        stream,
                        id: next.stream,
                        pending: io::Cursor::default(),
                    };
                    return talk(Start::new(tunnel), way, site);
                }
                let target = text(own(":path").unwrap_or_default())?;
                let pairs = fields
                    .into_iter()
                    .map(|(name, value)| Ok((text(name)?, text(value)?)))
                    .collect::<io::Result<Vec<_>>>()?;
                let request = Request::new(format!("{verb} {target} HTTP/2"), pairs.into_iter())?;
                open = Some((next.stream, request, Vec::new()));
            }
            h2::DATA => {
                let (_, _, body) = open.as_mut().ok_or(io::ErrorKind::InvalidData)?;
                body.extend(next.content()?);
            }
            _ => ended = false,
        }
        if let Some((id, request, body)) = open.take_if(|_| ended) {
            if request.target == "/refused" && way.requests > 0 {
                // REFUSED_STREAM: nothing was done with the request.
                let mut out = Vec::new();
                h2::frame(&mut out, h2::RST_STREAM, 0, id, &[0, 0, 0, 7]);
                stream.write_all(&out)?;
                stream.flush()?;
                continue;
            }
            let Some(reply) = reply(&request, &mut way, body)? else {
                return Ok(());
            };
            send(&mut stream, id, reply, request.verb == "HEAD")?;
        }
    }
}
