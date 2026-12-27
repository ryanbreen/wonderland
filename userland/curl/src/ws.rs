//! WebSocket (RFC 6455) as far as the command uses it: ask a web server for one,
//! and write what its messages hold until it ends the connection. The only
//! frames that go out answer pings and the end.
use super::{
    connect::{failure, Again, Line, Load, Place, Pool, Speech},
    door::{Door, Pass},
    login, message, meter,
    output::{How, FULL},
    request::{self, Ask},
    route, sign, talk, trace,
    transfer::{held, now, Fate, Try},
    Error, Payload, Result, BAD,
};
use bu_http::{
    auth::base64,
    url::{Scheme, Url},
    Paced,
};
use std::io::{BufRead, Write};

/// Random bytes, which a proxy between the two sides cannot foresee.
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    match bu_sys::random_bytes(&mut bytes) {
        Ok(n) if n == N => Ok(bytes),
        _ => Err(BAD),
    }
}

pub(crate) fn ws(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let opts = this.opts;
    let mut url = url.clone();
    url.scheme = match name {
        "wss" => Scheme::Https,
        _ => Scheme::Http,
    };
    let head = opts.has("head");
    let known = match this.away {
        true => login::beyond(opts, &url)?,
        false => login::login(opts, &url)?,
    };
    let signs = opts.has("aws-sigv4");
    let login = known.clone().filter(|_| !signs);
    let mut door = Door::server(opts, &url, login, !this.away).until(this.deadline);
    let verb = opts.get("request").unwrap_or(match this.body {
        _ if head => b"HEAD",
        Some(_) if this.put => b"PUT",
        Some(_) => b"POST",
        None => b"GET",
    });
    this.info.method = verb.to_vec();
    let path = route::path(opts, &url)?;
    this.info.proxied = !path.proxies.is_empty();
    let place = Place::new(opts, &url, path, !this.away)?;
    let mut early = Vec::new();
    // TLS offers no protocol, as in the reference.
    let mut line = Line::open(
        opts,
        this.shared,
        &url,
        place,
        Speech::Bare,
        this.deadline,
        &mut early,
        this.info,
    )?;
    this.info.reached = true;
    line.settle(opts, this.deadline);
    (this.info.remote, this.info.local) = line.ends();
    if opts.has("suppress-connect-headers") {
        early.clear();
    }

    let offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let own = this.body.filter(|_| this.put && offset > 0);
    let own = own.map(|body| Payload {
        bytes: body.bytes.after(offset),
        kind: None,
        sized: body.sized,
        asks: body.asks,
    });
    let body = own.as_ref().or(this.body);
    let bytes = request::hashed(body, door.hashes())?;
    let tunneled = line.place.path.tunneled && !line.place.path.proxies.is_empty();
    let tag = request::tag(opts);
    let pass = match signs {
        true => {
            let goes = |name: &[u8], _: &[u8]| request::goes(name, (!this.away, false), tunneled);
            let place = (&url, &goes as &dyn Fn(&[u8], &[u8]) -> bool);
            let signer = known.as_ref().map(|own| (&own.user[..], &own.password[..]));
            match signer {
                Some(login) => sign::pass(opts, place, login, verb, body, tag.as_deref(), now())?,
                None => Pass::default(),
            }
        }
        false => door.pass(&mut line.login, &url, (verb, &url.target, &bytes))?,
    };
    let referer = match this.away {
        true => this.info.referer.clone(),
        false => opts.get("referer").map(|text| {
            let text = text.strip_suffix(b";auto").unwrap_or(text);
            text.to_vec()
        }),
    };
    this.info.referer = referer.clone().filter(|text| !text.is_empty());
    let key = base64(&random::<16>()?);
    let ask = Ask {
        login: pass,
        entry: Pass::default(),
        url: &url,
        trusted: this.trusted(),
        near: false,
        proxy: line.place.path.reader(),
        tunneled,
        upgrade: false,
        framed: false,
        socket: Some(&key),
        verb,
        body,
        withheld: false,
        asks: true,
        offset,
        all: this.body.map_or(0, |body| body.bytes.len()),
        cookies: None,
        since: this.job.plan.since,
        tag: tag.as_deref(),
        referer: this.info.referer.as_deref(),
        used: None,
    };
    let (text, chunked) = request::build(opts, &ask)?;
    if trace::on() {
        this.identify(&text, known.is_some());
    }
    let load = body.map(|body| Load {
        bytes: &body.bytes,
        chunked,
        patience: request::expects(&text).then(|| request::patience(opts)),
    });
    let limits = (opts.size("limit-rate"), this.deadline);
    let mut headers = Vec::new();
    line.switches = true;
    let shape = (head, false);
    let reply = line.exchange(&text, load, shape, limits, &mut headers, this.info);
    let reply = reply.map_err(|(_, error): (Again, _)| error)?;
    this.note(&reply, &headers);
    if reply.status != 401 {
        door.proven(&url, &reply)?;
    }
    if let Some(file) = &mut *held(&this.job.plan.dump) {
        let written = file
            .write_all(&early)
            .and_then(|()| file.write_all(&headers));
        written.and_then(|()| file.flush()).map_err(|_| FULL)?;
    }
    let id = line.id;
    if reply.status != 101 {
        this.tell(
            &headers[..headers.len() - 2],
            &Fate {
                over: true,
                ..Fate::default()
            },
        );
        let text = format!("Refused WebSockets upgrade: {}", reply.status);
        let error = talk::failed(22, text);
        trace::answered(b"\r\n");
        return Err(over(this, id, error));
    }
    this.tell(&headers, &Fate::default());
    // Neither a length nor a coding means anything here.
    this.info.expected = None;
    meter::expect(None);
    trace::info("[WS] Received 101, switch to WebSocket");
    if head {
        return Err((52, "Empty reply from server"));
    }
    take(this, &mut line)?;
    this.sink.finish()?;
    meter::last();
    // The conversation is over, so nothing else can use the connection.
    line.leave(reply.lasts(), &mut Pool::default());
    Ok(())
}

/// The end of a connection whose error the trace has already.
fn over(this: &mut Try, id: u64, error: Error) -> Error {
    trace::info(&format!("closing connection #{id}"));
    this.info.ended = true;
    error
}

/// Write what comes until the end of the connection.
fn take(this: &mut Try, line: &mut Line) -> Result<()> {
    let opts = this.opts;
    let most = opts.size("max-filesize").unwrap_or(u64::MAX);
    let mut paced = Paced::new(&mut *this.sink, opts.size("limit-rate"), this.deadline)
        .since(this.info.start)
        .whole();
    let mut frames = Frames::default();
    let mut text = Vec::new();
    this.info.size = 0;
    line.body();
    let result = loop {
        let bytes = match line.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) => break Err(failure(error)),
        };
        if bytes.is_empty() {
            break frames.end();
        }
        // As in the reference, the frames count as they come, with their heads.
        let count = bytes.len();
        let room = most - this.info.size;
        let large = count as u64 > room;
        let count = if large { room as usize } else { count };
        text.clear();
        let wrong = frames.read(&bytes[..count], &mut text);
        line.consume(count);
        meter::got(count);
        this.info.size += count as u64;
        if let Err(error) = paced.write_all(&text) {
            break Err(failure(error));
        }
        for ping in frames.pings.drain(..) {
            trace::info("[WS] auto-respond to PING with a PONG");
            line.give(&frame(PONG, &ping, random()?))
                .map_err(super::transfer::sending)?;
        }
        if let Err(text) = wrong {
            let error = talk::failed(56, format!("[WS] {text}"));
            // As often as in the reference.
            trace::info("[WS] decode error 56");
            trace::info("[WS] decode error 56");
            return Err(over(this, line.id, error));
        }
        if frames.closed {
            // Each side says once that it ends the connection (section 5.5.1),
            // and a server can wait for that. One that did not has all it needs.
            let _ = line.give(&frame(CLOSE, &frames.code, random()?));
            break frames.end();
        }
        if large {
            let text = format!("Exceeded the maximum allowed file size ({most}) with {most} bytes");
            break Err(message(63, text));
        }
    };
    result.map_err(|error| this.sink.cause(error))
}

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// A short frame of this side, whose bytes are always masked (section 5.3).
fn frame(kind: u8, text: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0x80 | kind, 0x80 | text.len() as u8];
    out.extend(mask);
    out.extend(text.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

/// The frames of a server (section 5.2), as their bytes arrive.
#[derive(Default)]
struct Frames {
    /// The start of a frame, until all of it is there.
    head: Vec<u8>,
    kind: u8,
    left: u64,
    /// A message goes on in the next frame.
    open: bool,
    ping: Vec<u8>,
    /// What the server wants back.
    pings: Vec<Vec<u8>>,
    /// The number at the start of a close frame, and whether all of one came.
    code: Vec<u8>,
    closed: bool,
}
impl Frames {
    /// Whether nothing is missing.
    fn whole(&self) -> bool {
        self.head.is_empty() && self.left == 0 && !self.open
    }
    fn end(&self) -> Result<()> {
        let cut = (18, "the connection ended within a message");
        self.whole().then_some(()).ok_or(cut)
    }
    /// Add what the bytes hold to the output, up to the first mistake or the
    /// end of a close frame, after which nothing counts. As in the reference,
    /// that includes the text of a pong and of a close frame.
    fn read(&mut self, mut bytes: &[u8], out: &mut Vec<u8>) -> std::result::Result<(), String> {
        while let Some(&byte) = bytes.first().filter(|_| !self.closed) {
            if self.left == 0 {
                self.head.push(byte);
                bytes = &bytes[1..];
                self.start()?;
                if self.left > 0 || !self.head.is_empty() {
                    continue;
                }
            } else {
                let count = usize::try_from(self.left).map_or(bytes.len(), |n| n.min(bytes.len()));
                let (own, rest) = bytes.split_at(count);
                match self.kind {
                    PING => self.ping.extend(own),
                    _ => out.extend(own),
                }
                if self.kind == CLOSE {
                    let room = 2 - self.code.len();
                    self.code.extend(own.iter().take(room));
                }
                bytes = rest;
                self.left -= count as u64;
            }
            if self.left == 0 && self.kind == PING {
                self.pings.push(std::mem::take(&mut self.ping));
            }
            self.closed = self.left == 0 && self.kind == CLOSE;
        }
        Ok(())
    }
    /// See whether the start of a frame is there, and whether it makes sense.
    fn start(&mut self) -> std::result::Result<(), String> {
        let first = self.head[0];
        let (kind, last) = (first & 15, first & 0x80 != 0);
        let name = match kind {
            CONTINUATION => "",
            TEXT => "TEXT",
            BINARY => "BINARY",
            CLOSE => "CLOSE",
            PING => "PING",
            _ => "PONG",
        };
        if first & 0x70 != 0 {
            return Err(format!("invalid reserved bits: {first:02x}"));
        }
        if !matches!(kind, CONTINUATION | TEXT | BINARY | CLOSE | PING | PONG) {
            return Err(format!("invalid opcode: {first:02x}"));
        }
        let control = kind >= CLOSE;
        if control && !last {
            return Err(format!("invalid fragmented {name} frame"));
        }
        if kind == CONTINUATION && !self.open {
            return Err("no ongoing fragmented message to resume".into());
        }
        if matches!(kind, TEXT | BINARY) && self.open {
            return Err(format!("fragmented message interrupted by new {name} msg"));
        }
        let Some(&size) = self.head.get(1) else {
            return Ok(());
        };
        if size & 0x80 != 0 {
            return Err("masked input frame".into());
        }
        if control && size > 125 {
            return Err(format!("received {name} frame is too big"));
        }
        let more = match size {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        if self.head.len() < 2 + more {
            return Ok(());
        }
        let long = self.head[2..].iter();
        let long = long.fold(0, |sum: u64, byte| sum << 8 | u64::from(*byte));
        if long > i64::MAX as u64 {
            return Err("frame length longer than 64 signed not supported".into());
        }
        self.left = if more > 0 { long } else { u64::from(size) };
        self.kind = kind;
        if !control {
            self.open = !last;
        }
        self.head.clear();
        Ok(())
    }
}

#[test]
fn messages() {
    let read = |parts: &[&[u8]]| {
        let (mut frames, mut out) = (Frames::default(), Vec::new());
        let end = parts
            .iter()
            .try_for_each(|part| frames.read(part, &mut out));
        (out, frames.whole(), frames.pings.clone(), end.err())
    };
    // Every way to cut the bytes reads the same.
    let all = b"\x01\x02ab\x89\x03abc\x80\x7e\x00\x02cd\x82\x00\x89\x00";
    for at in 0..all.len() {
        let (start, end) = all.split_at(at);
        let pings = vec![b"abc".to_vec(), Vec::new()];
        assert_eq!(read(&[start, end]), (b"abcd".to_vec(), true, pings, None));
    }
    for (bytes, out) in [
        (&b"\x81\x05he"[..], &b"he"[..]),
        (b"\x81", b""),
        (b"\x01\x01a", b"a"),
        (b"\x89\x02a", b""),
    ] {
        assert_eq!(read(&[bytes]), (out.to_vec(), false, Vec::new(), None));
    }
    for (bytes, text) in [
        (&b"\x81\x01a\x83"[..], "invalid opcode: 83"),
        (b"\xc1", "invalid reserved bits: c1"),
        (
            b"\x81\x01a\x01\x01a\x01",
            "fragmented message interrupted by new TEXT msg",
        ),
        (
            b"\x81\x7f\x80\0\0\0\0\0\0\0",
            "frame length longer than 64 signed not supported",
        ),
    ] {
        assert_eq!(read(&[bytes]).3.as_deref(), Some(text));
    }
}
#[test]
fn ends() {
    // Nothing counts after a close frame, and only its number goes back.
    for (bytes, out, code, whole) in [
        (
            &b"\x81\x01a\x88\x05\x03\xe8bye\xff"[..],
            &b"a\x03\xe8bye"[..],
            &b"\x03\xe8"[..],
            true,
        ),
        (b"\x88\x00\x81", b"", b"", true),
        (b"\x01\x01a\x88\x00", b"a", b"", false),
    ] {
        for at in 0..=bytes.len() {
            let (mut frames, mut text) = (Frames::default(), Vec::new());
            for part in [&bytes[..at], &bytes[at..]] {
                assert_eq!(frames.read(part, &mut text), Ok(()));
            }
            assert!(frames.closed);
            assert_eq!((&text[..], &frames.code[..]), (out, code));
            assert_eq!(frames.whole(), whole);
        }
    }
}
#[test]
fn answers() {
    assert_eq!(
        frame(PONG, b"abcde", [1, 2, 3, 4]),
        *b"\x8a\x85\x01\x02\x03\x04````d"
    );
}
