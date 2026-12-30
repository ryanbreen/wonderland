//! A web server that tells how each request reached it: over which
//! connection, through which proxy, and with which TLS and HTTP. It plays the
//! proxies too, one after another on the same connection, and serves until a
//! connection brings nothing.
use super::{check, TIME};
use bu_http::{
    auth,
    h2::{self, hpack, Frame},
};
use bu_krb5::{crypt::Kind, fixture as kerberos};
use bu_ntlm::{flags, Challenge, Login};
use bu_tls::{
    fixture::{self, Local, Staple},
    Version,
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream, UdpSocket},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    thread,
    time::Duration,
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

/// HTTP_1_1_REQUIRED (RFC 9113 section 7).
const OLDER: u8 = 13;
/// End a stream with an error.
fn reset(stream: &mut impl Write, id: u32, code: u8) -> io::Result<()> {
    let mut out = Vec::new();
    h2::frame(&mut out, h2::RST_STREAM, 0, id, &[0, 0, 0, code]);
    stream.write_all(&out)?;
    stream.flush()
}

/// How a connection got here, and the requests that it brought.
#[derive(Default)]
struct Way {
    text: String,
    requests: usize,
    /// Whether NTLM logged the connection in, at the server and at the proxy.
    known: [bool; 2],
    /// The requests that brought no login yet.
    before: String,
    /// The version of /tag, which each PUT makes anew, and its size.
    tag: (usize, usize),
}
struct Request {
    verb: String,
    target: String,
    /// The first line and the fields, without what names the client.
    text: String,
    length: usize,
    upgrade: bool,
    /// The version that the request is for.
    wants: Option<String>,
    /// The messages of NTLM for the server and for the proxy.
    ntlm: [Vec<u8>; 2],
    /// The answers to the tokens of Kerberos that were good.
    tickets: [Option<Vec<u8>>; 2],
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
            wants: None,
            ntlm: Default::default(),
            tickets: Default::default(),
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
                "if-match" => {
                    request.wants = Some(value.trim_matches('"').to_owned());
                    value
                }
                name @ ("authorization" | "proxy-authorization") => {
                    let place = usize::from(name.starts_with("proxy"));
                    if let Some(token) = value.strip_prefix("Negotiate ") {
                        let (shown, answer) = ticket(token);
                        request.tickets[place] = answer;
                        request.text += &format!("{name}: Negotiate {shown}\n");
                        continue;
                    }
                    let token = value.strip_prefix("NTLM ").map(str::as_bytes);
                    let message = token.and_then(auth::unbase64).unwrap_or_default();
                    let shown = answer(&message, b"p").map_or(value, |answer| answer.1);
                    request.ntlm[place] = message;
                    shown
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

/// The realm of the cases with Kerberos. The cache of its user alice is in their files.
fn known() -> kerberos::Realm {
    let services = [
        ("HTTP/www.example.test", Kind::Aes256Sha1),
        ("HTTP/proxy.example.test", Kind::Aes128Sha1),
        ("HTTP/localhost", Kind::Aes256Sha2),
        ("other/www.example.test", Kind::Aes128Sha2),
        ("imap/www.example.test", Kind::Aes256Sha1),
    ];
    kerberos::Realm {
        name: "EXAMPLE.TEST".into(),
        services: services.map(|(name, kind)| (name.into(), kind)).into(),
        others: Vec::new(),
    }
}
/// Give out tickets until the case is over, or hear the questions and say nothing.
pub(super) fn realm(socket: &UdpSocket, over: &AtomicBool, silent: bool) -> io::Result<()> {
    let realm = known();
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut question = vec![0; 1 << 16];
    while !over.load(Relaxed) {
        if let (Ok((size, client)), false) = (socket.recv_from(&mut question), silent) {
            socket.send_to(&realm.answer(&question[..size]), client)?;
        }
    }
    Ok(())
}
/// What to show of a token, which is another one each time, and the answer to a good one.
fn ticket(token: &str) -> (String, Option<Vec<u8>>) {
    let end = bu_tls::endpoint(&fixture::identity()).unwrap_or_default();
    let binding = [b"tls-server-end-point:", &end[..]].concat();
    let token = auth::unbase64(token.as_bytes()).unwrap_or_default();
    let Some((guest, answer)) = kerberos::accept(&token, &binding) else {
        return ("wrong".into(), None);
    };
    let mut shown = format!("{} for {}", guest.client, guest.server);
    for (more, yes) in [(", bound to the certificate", guest.bound), (", with a ticket", guest.gave)] {
        shown += if yes { more } else { "" };
    }
    (shown, Some(answer))
}
/// What a server or a proxy with Negotiate says, and whether it knows the client. The word
/// that names it tells whether it takes a login of another kind too, or has a false proof.
fn negotiate(request: &Request, front: bool) -> Option<(bool, String)> {
    let mut words = request.target.split(['/', '.', ':']);
    let kind = words.find(|word| word.starts_with("negotiate"))?;
    let Some(mut answer) = request.tickets[usize::from(front)].clone() else {
        let more = if kind == "negotiate-any" { ", Basic realm=\"r\"" } else { "" };
        return Some((false, format!("Negotiate{more}")));
    };
    if let Some(last) = answer.last_mut().filter(|_| kind == "negotiate-false") {
        *last ^= 1;
    }
    let answer = auth::base64(&answer);
    Some((true, format!("Negotiate {}", String::from_utf8_lossy(&answer))))
}

/// The number and the facts in the server's challenge.
const NONCE: [u8; 8] = [1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const FACTS: &[u8] = &[2, 0, 4, 0, b'L', 0, b'B', 0, 0, 0, 0, 0];
/// A challenge without the facts, whose answer has no random part.
pub(super) fn plain_challenge() -> Vec<u8> {
    let mut text = b"NTLMSSP\0\x02\0\0\0\0\0\0\0\x38\0\0\0".to_vec();
    text.extend((flags::UNICODE | flags::NTLM).to_le_bytes());
    text.extend(NONCE);
    text.extend([0; 24]);
    text
}
/// Whether the third message of NTLM knows the password, and what to show of
/// it. An answer of version 2 has a random part, so words stand for it.
pub(super) fn answer(message: &[u8], password: &[u8]) -> Option<(bool, String)> {
    let part = |at: usize| {
        let size = u16::from_le_bytes(message.get(at..at + 2)?.try_into().ok()?);
        let start = u32::from_le_bytes(message.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        message.get(start..start + usize::from(size))
    };
    if message.get(8) != Some(&3) {
        return None;
    }
    let wide = message.get(60)? & 1 != 0;
    let name = |at| Some(part(at)?.iter().copied().step_by(1 + usize::from(wide)));
    let (domain, user): (Vec<u8>, Vec<u8>) = (name(28)?.collect(), name(36)?.collect());
    let nt = part(20)?;
    let login = Login {
        domain: &domain,
        user: &user,
        password,
    };
    if nt.len() < 32 {
        let challenge = Challenge {
            flags: 0,
            nonce: NONCE,
            info: Vec::new(),
        };
        let proof = bu_ntlm::prove(&challenge, &login, [0; 8], 0);
        let known = proof.nt == nt;
        let shown = format!("NTLM {}", String::from_utf8_lossy(&auth::base64(message)));
        return Some((known, shown));
    }
    let key = bu_ntlm::login_key(&login);
    let proof = bu_mac::hmac("md5", &key, &[&NONCE, &nt[16..]]);
    let known = proof == nt[..16] && nt.len() == 16 + 28 + FACTS.len() + 4;
    let who = [&domain[..], &user].map(String::from_utf8_lossy).join("\\");
    let known = known && nt[44..].starts_with(FACTS);
    let shown = format!(
        "NTLM answer of {who}, {}",
        if known { "proved" } else { "wrong" }
    );
    Some((known, shown))
}
/// What a server or a proxy with NTLM says to a client that it does not know.
/// The word that names it chooses the challenge.
fn ntlm(request: &Request, way: &mut Way, front: bool) -> Option<String> {
    let mut words = request.target.split(['/', '.', ':']);
    // Nobody needs a login for ntlm-free.
    let kind = words.find(|word| word.starts_with("ntlm") && *word != "ntlm-free")?;
    let place = usize::from(front);
    let message = &request.ntlm[place];
    way.known[place] |= kind != "ntlm-no" && answer(message, b"p").is_some_and(|answer| answer.0);
    if way.known[place] {
        return None;
    }
    way.before += &format!("{}\n", request.text);
    if message.get(8) != Some(&1) {
        return Some(if kind == "ntlm-any" {
            "NTLM, Basic realm=\"r\"".into()
        } else {
            "NTLM".into()
        });
    }
    let mut told = flags::UNICODE | flags::NTLM;
    if kind != "ntlm1" {
        told |= flags::EXTENDED | flags::TARGET_INFO;
    }
    let mut text = b"NTLMSSP\0\x02\0\0\0\0\0\0\0\x38\0\0\0".to_vec();
    text.extend(told.to_le_bytes());
    text.extend(NONCE);
    text.extend([0; 8]);
    let size = FACTS.len() as u8;
    let start = if kind == "ntlm-facts" { 200 } else { 56 };
    text.extend([size, 0, size, 0, start, 0, 0, 0]);
    text.extend([0; 8]);
    text.extend(FACTS);
    if kind == "ntlm-bad" {
        text.truncate(31);
    }
    Some(format!(
        "NTLM {}",
        String::from_utf8_lossy(&auth::base64(&text))
    ))
}

pub(super) fn serve(first: TcpStream, listener: TcpListener, port: u16) -> io::Result<()> {
    let newest = match port {
        29434 | 29441 => Version::Tls12,
        29442 => Version::Tls11,
        29443 => Version::Tls10,
        _ => Version::Tls13,
    };
    let keep = fixture::Keep::default();
    let keep = Some(&keep).filter(|_| matches!(port, 29439 | 29440));
    let early = if port == 29440 { 1 << 17 } else { 2000 };
    thread::scope(|scope| {
        let mut next = Some(first);
        for connection in 1.. {
            let stream = match next.take() {
                Some(stream) => stream,
                None => listener.accept()?.0,
            };
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(TIME))?;
            stream.set_write_timeout(Some(TIME))?;
            if stream.peek(&mut [0])? == 0 {
                break;
            }
            let way = Way {
                text: format!("connection {connection}"),
                ..Way::default()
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
            site.extended = port != 29441;
            let staple = staples.get(connection - 1).copied();
            site.staple = staple.unwrap_or(Some(Staple::Good));
            (site.keep, site.early) = (keep, early);
            // The fourth connection does not take what comes ahead.
            site.takes = connection != 4;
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
                let version = tls.version as u8;
                let agreed = agreed.unwrap_or("none".into());
                way.text += &format!(", TLS 1.{version}, ALPN {agreed}");
                if tls.known {
                    way.text += ", certificate shown";
                }
                if tls.resumed {
                    way.text += &format!(", session taken up, {} bytes ahead", tls.ahead);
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
    /// The field that asks for a login, or for something else.
    asks: Option<(&'static str, String)>,
    location: &'static str,
    /// The media type, if the reply names one.
    kind: &'static str,
    body: Vec<u8>,
    /// End the connection after the reply.
    last: bool,
    /// Over HTTP/2, reset the stream after the body instead of its end.
    cut: bool,
    /// Over HTTP/2, a field follows the body.
    after: bool,
}
/// DNS over HTTPS (RFC 8484), for a client that asks as it should. All the names
/// are at 127.0.0.1, but those of missing.test and of broken.test.
fn names(request: &Request, body: &[u8]) -> Reply {
    use crate::dns::question;
    const KIND: &str = "application/dns-message";
    let has = |name: &str, value: &str| {
        let mut fields = request
            .text
            .lines()
            .filter_map(|line| line.split_once(": "));
        fields.any(|(own, given)| own.eq_ignore_ascii_case(name) && given == value)
    };
    let quiet = !request
        .text
        .to_ascii_lowercase()
        .contains("\nauthorization: ");
    let asks = request.verb == "POST" && has("Content-Type", KIND) && has("Accept", "*/*");
    let asked = question(body).filter(|_| asks && quiet && body.starts_with(&[0, 0, 1, 0]));
    let mut reply = Reply {
        status: 200,
        asks: None,
        location: "",
        kind: KIND,
        body: Vec::new(),
        last: false,
        cut: false,
        after: false,
    };
    let Some((name, end, kind)) = asked else {
        reply.status = 400;
        return reply;
    };
    let mut out = body[..end].to_vec();
    out[2..4].copy_from_slice(&[0x81, 0x80]);
    // A record of the name in the question, or of another one.
    let mut add = |owner: &[u8], kind: u8, data: &[u8]| {
        out[7] += 1;
        out.extend(owner);
        out.extend([0, kind, 0, 1, 0, 0, 0, 60, 0, data.len() as u8]);
        out.extend(data);
    };
    let own = b"\xc0\x0c";
    match &name[..] {
        b"missing.test" => out[3] |= 3,
        b"broken.test" => out[3] |= 2,
        b"alias.test" => {
            add(own, 5, b"\x01a\x04test\0");
            if kind == 1 {
                add(b"\x01a\x04test\0", 1, &[127, 0, 0, 1]);
            }
        }
        _ if kind == 1 => add(own, 1, &[127, 0, 0, 1]),
        _ => {}
    }
    if name == b"plain.test" {
        reply.kind = "text/plain";
    }
    reply.body = out;
    reply
}

/// None ends the connection without a reply.
fn reply(request: &Request, way: &mut Way, body: Vec<u8>) -> io::Result<Option<Reply>> {
    way.requests += 1;
    let front = request.target.starts_with("http:");
    let (status, name) = if front {
        (407, "Proxy-Authenticate")
    } else {
        (401, "WWW-Authenticate")
    };
    let ticket = negotiate(request, front);
    let stranger = ticket.as_ref().filter(|(known, _)| !known);
    if let Some(ask) = stranger.map(|(_, ask)| ask.clone()).or_else(|| ntlm(request, way, front)) {
        return Ok(Some(Reply {
            status,
            last: ask.len() > 32 && request.target.ends_with("-last"),
            asks: Some((name, ask)),
            location: "",
            kind: "",
            body: format!("refused {}\n", way.requests).into_bytes(),
            cut: false,
            after: false,
        }));
    }
    let (version, _) = way.tag;
    let wanted = request.wants.as_ref();
    let fits = wanted.is_none_or(|wants| *wants == version.to_string());
    if request.target == "/tag" && request.verb == "PUT" && fits {
        way.tag = (version + 1, body.len());
    }
    if request.target == "/dns" {
        return Ok(Some(names(request, &body)));
    }
    let mut reply = Reply {
        status: 200,
        asks: ticket.map(|(_, answer)| (name, answer)),
        location: "",
        kind: "",
        body: (std::mem::take(&mut way.before)
            + &format!(
                "{}, request {}\n{}\n{}",
                way.text,
                way.requests,
                request.text,
                text(body)?
            ))
            .into_bytes(),
        last: request.target == "/last",
        cut: request.target == "/cut",
        after: request.target == "/after",
    };
    match &request.target[..] {
        // Some servers give up on a connection just when it is used again.
        "/lost" if way.requests > 1 => return Ok(None),
        "/hop" => {
            (reply.status, reply.location) = (302, "/end");
            reply.body = b"moved\n".to_vec();
        }
        // Nothing listens there.
        "/gone" => (reply.status, reply.location) = (302, "https://127.0.0.1:29380/"),
        "/hsts" => reply.asks = Some(("Strict-Transport-Security", "max-age=1000".into())),
        "/hsts-end" => reply.asks = Some(("Strict-Transport-Security", "max-age=0".into())),
        "/service" => {
            reply.asks = Some(("Alt-Svc", "h2=\"localhost:29433\"; ma=600".into()));
        }
        "/tag" => {
            let (version, size) = way.tag;
            reply.status = if fits { 200 } else { 412 };
            let news = format!("version {version} has {size} bytes\n");
            reply.body.extend(news.bytes());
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
    if request.target.ends_with("/early") {
        // The reply does not wait for the body, which goes nowhere.
        stream.write_all(b"HTTP/1.1 413 Reply\r\nContent-Length: 6\r\n\r\nearly\n")?;
        stream.flush()?;
        io::copy(stream, &mut io::sink())?;
        return Ok(Next::End);
    }
    let body = bytes(stream, request.length)?;
    if request.verb == "CONNECT" {
        let ticket = negotiate(&request, true);
        let stranger = ticket.as_ref().filter(|(known, _)| !known);
        if let Some(ask) = stranger.map(|(_, ask)| ask.clone()).or_else(|| ntlm(&request, way, true)) {
            let reply = format!(
                "HTTP/1.1 407 Reply\r\nProxy-Authenticate: {ask}\r\nContent-Length: 4\r\n\r\nnot\n"
            );
            stream.write_all(reply.as_bytes())?;
            return Ok(Next::Request);
        }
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
        let answer = ticket.map(|(_, answer)| format!("Proxy-Authenticate: {answer}\r\n"));
        let answer = answer.unwrap_or_default();
        stream.write_all(format!("HTTP/1.1 200 OK\r\n{answer}\r\n").as_bytes())?;
        if request.target.ends_with(":25") {
            return mail(stream).map(|()| Next::End);
        }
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
    if let Some((name, value)) = &reply.asks {
        out += &format!("{name}: {value}\r\n");
    }
    if !reply.kind.is_empty() {
        out += &format!("Content-Type: {}\r\n", reply.kind);
    }
    if reply.last {
        out += "Connection: close\r\n";
    }
    out += &format!("Content-Length: {}\r\n\r\n", reply.body.len());
    let mut out = out.into_bytes();
    if request.verb != "HEAD" {
        out.extend(&reply.body);
    }
    // A reply that no one asked for must not answer the next request.
    let more = b"HTTP/1.1 200 Reply\r\nContent-Length: 6\r\n\r\nforged";
    let parts = [&out[..], more];
    let count = if request.target == "/extra" { 2 } else { 1 };
    stream.write_parts(&parts[..count])?;
    Ok(if reply.last { Next::End } else { Next::Request })
}

/// The mail server behind a tunnel, which takes everything.
fn mail(stream: &mut impl Stream) -> io::Result<()> {
    stream.write_all(b"220 h.test\r\n")?;
    let mut data = false;
    loop {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            line.push(byte(stream)?);
        }
        let answer: &[u8] = match &line[..] {
            b".\r\n" if data => {
                data = false;
                b"250 taken\r\n"
            }
            _ if data => continue,
            b"DATA\r\n" => {
                data = true;
                b"354 go on\r\n"
            }
            b"QUIT\r\n" => return stream.write_all(b"221 bye\r\n"),
            _ => b"250 h.test\r\n",
        };
        stream.write_all(answer)?;
    }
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
        if !reply.kind.is_empty() {
            hpack::encode(&mut block, b"content-type", reply.kind.as_bytes());
        }
        if let Some((name, value)) = &reply.asks {
            hpack::encode(&mut block, name.to_lowercase().as_bytes(), value.as_bytes());
        }
        let length = reply.body.len().to_string();
        hpack::encode(&mut block, b"content-length", length.as_bytes());
        let mut out = Vec::new();
        h2::headers(&mut out, id, &block, bare);
        if !bare {
            let mut parts = reply.body.chunks(16384).peekable();
            while let Some(part) = parts.next() {
                let last = parts.peek().is_none() && !(reply.cut || reply.after);
                h2::frame(&mut out, h2::DATA, u8::from(last) * h2::END, id, part);
            }
        }
        if reply.after && !bare {
            let mut block = Vec::new();
            hpack::encode(&mut block, b"after", b"all");
            h2::frame(&mut out, h2::HEADERS, h2::END | h2::END_HEADERS, id, &block);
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
                    if place.starts_with("older.") {
                        reset(&mut stream, next.stream, OLDER)?;
                        continue;
                    }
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
                if !ended {
                    // Let the client send as much again (RFC 9113 section 6.9).
                    let mut out = Vec::new();
                    let size = (next.payload.len() as u32).to_be_bytes();
                    for stream in [0, next.stream] {
                        h2::frame(&mut out, h2::WINDOW_UPDATE, 0, stream, &size);
                    }
                    stream.write_all(&out)?;
                }
            }
            _ => ended = false,
        }
        if let Some((id, request, body)) = open.take_if(|_| ended) {
            if request.target == "/refused" && way.requests > 0 {
                // REFUSED_STREAM: nothing was done with the request.
                reset(&mut stream, id, 7)?;
                continue;
            }
            if request.target == "/older" {
                reset(&mut stream, id, OLDER)?;
                continue;
            }
            let Some(reply) = reply(&request, &mut way, body)? else {
                return Ok(());
            };
            let last = reply.last;
            if last {
                // GOAWAY: this connection takes no more requests.
                let mut out = Vec::new();
                h2::frame(&mut out, 7, 0, 0, &[0, 0, 0, id as u8, 0, 0, 0, 0]);
                stream.write_all(&out)?;
            }
            send(&mut stream, id, reply, request.verb == "HEAD")?;
            if last {
                // What the client still says must not reset the connection.
                return io::copy(&mut stream, &mut io::sink()).map(drop);
            }
        }
    }
}
