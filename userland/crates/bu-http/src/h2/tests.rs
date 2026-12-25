use super::*;
use crate::Response;
use std::{cell::Cell, rc::Rc};

/// One request after another over a connection, as a client without threads
/// makes them. A body and its reply take turns.
struct Exchange<S> {
    mux: Mux<S>,
    id: u32,
    rest: Vec<u8>,
    out: Vec<u8>,
    at: usize,
    /// Set while the client has nothing to send.
    waits: Rc<Cell<bool>>,
}
impl<S: Read + Write> Exchange<S> {
    fn new(io: S, waits: Rc<Cell<bool>>) -> Self {
        Self {
            mux: Mux::new(io),
            id: 0,
            rest: Vec::new(),
            out: Vec::new(),
            at: 0,
            waits,
        }
    }
    fn idle(&self) -> bool {
        self.at == self.out.len() && self.mux.done(self.id) && self.mux.open()
    }
    fn trailer(&mut self) -> Vec<u8> {
        self.mux.trailer(self.id)
    }
    fn ask(&mut self, request: &[u8], secure: bool, body: bool) -> io::Result<()> {
        self.mux.leave(self.id);
        self.id = self.mux.ask(request, secure, body, |_| ())?;
        self.mux.flush()
    }
    /// Send a part of the body, and tell whether that was possible.
    fn feed(&mut self) -> io::Result<bool> {
        let room = self.mux.room(self.id);
        let size = room.unwrap_or(0).min(FRAME).min(self.rest.len());
        if size == 0 {
            return Ok(false);
        }
        self.mux.part(self.id, &self.rest[..size]);
        self.rest.drain(..size);
        if self.rest.is_empty() {
            self.mux.finish(self.id);
        }
        self.mux.flush().map(|()| true)
    }
    /// Send a body until the reply begins. What is left goes out later.
    fn send(&mut self, body: &[u8]) -> io::Result<()> {
        self.rest = body.to_vec();
        while !self.rest.is_empty() && !self.mux.heard(self.id).1 && !self.mux.ready(self.id) {
            let fed = self.feed()?;
            self.waits.set(!fed);
            self.mux.turn()?;
        }
        Ok(())
    }
}
impl<S: Read + Write> Read for Exchange<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() && !buf.is_empty() {
            self.at = 0;
            self.out.clear();
            let fed = self.feed()?;
            match self.mux.read(self.id, &mut self.out)? {
                Got::Bytes => break,
                Got::End => return Ok(0),
                Got::Nothing => {}
            }
            self.waits.set(!fed);
            self.mux.turn()?;
        }
        let n = (&self.out[self.at..]).read(buf)?;
        self.at += n;
        Ok(n)
    }
}

/// A server that has its frames ready, and sends the next one each time that
/// the client waits.
struct Script(io::Cursor<Vec<u8>>, Vec<u8>, Rc<Cell<bool>>);
impl Script {
    fn new(frames: Vec<u8>) -> Self {
        Self(
            io::Cursor::new(frames),
            Vec::new(),
            Rc::new(Cell::new(true)),
        )
    }
    fn exchange(self) -> Exchange<Self> {
        let waits = self.2.clone();
        Exchange::new(self, waits)
    }
}
impl Read for Script {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if !self.2.get() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        // No more than one frame at a time.
        let rest = &self.0.get_ref()[self.0.position() as usize..];
        let size = Frame::read(&mut &rest[..]).map_or(rest.len(), |f| 9 + f.payload.len());
        let most = out.len().min(size);
        self.0.read(&mut out[..most])
    }
}
impl Write for Script {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.1.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
const ASK: &[u8] = b"GET /a HTTP/1.1\r\nHost: h\r\nConnection: close\r\nX-Own: yes\r\n\r\n";

fn block(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut block = Vec::new();
    for (name, value) in fields {
        hpack::encode(&mut block, name.as_bytes(), value.as_bytes());
    }
    block
}
/// The frames of a server that begins as it has to.
fn server(frames: &[(u8, u8, u32, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    frame(&mut out, SETTINGS, 0, 0, &[]);
    for (kind, flags, stream, payload) in frames {
        frame(&mut out, *kind, *flags, *stream, payload);
    }
    out
}
/// The header and the body of the reply.
fn fetch(replies: Vec<u8>) -> io::Result<(String, Vec<u8>, Vec<u8>)> {
    let script = Script::new(replies);
    let mut exchange = script.exchange();
    exchange.ask(ASK, true, false)?;
    let mut input = BufReader::new(exchange);
    let (mut head, mut body) = (Vec::new(), Vec::new());
    Response::read_two(&mut input, false, &mut head)?.copy_body(&mut input, &mut body)?;
    if io::BufRead::fill_buf(&mut input)?.is_empty() {
        head.extend(input.get_mut().trailer());
    }
    let sent = std::mem::take(&mut input.get_mut().mux.io.1);
    Ok((String::from_utf8_lossy(&head).into_owned(), body, sent))
}
fn fault(replies: Vec<u8>) -> Fault {
    let error = fetch(replies).unwrap_err();
    Fault::of(&error).unwrap_or_else(|| panic!("{error:?}"))
}

#[test]
fn a_reply_in_pieces() {
    let early = block(&[(":status", "103"), ("link", "</s>")]);
    let head = block(&[(":status", "200"), ("content-length", "4"), ("x-a", "b")]);
    let trailer = block(&[("x-sum", "1")]);
    let padded = [&[2, 0, 0, 0, 0, 9][..], &head[..3], &[0, 0]].concat();
    let (head, body, sent) = fetch(server(&[
        (PING, 0, 0, b"12345678"),
        (HEADERS, END_HEADERS, 1, &early),
        (HEADERS, PADDED | PRIORITIZED, 1, &padded),
        (CONTINUATION, END_HEADERS, 1, &head[3..]),
        (DATA, PADDED, 1, b"\x01ab\0"),
        (0xbe, 0, 7, b"of an extension"),
        (GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]),
        (DATA, 0, 1, b"cd"),
        (HEADERS, END | END_HEADERS, 1, &trailer),
    ]))
    .unwrap();
    assert_eq!(
        head,
        "HTTP/2 103 \r\nlink: </s>\r\n\r\nHTTP/2 200 \r\ncontent-length: 4\r\nx-a: b\r\n\r\nx-sum: 1\r\n"
    );
    assert_eq!(body, b"abcd");
    // The request, and answers to the settings and the ping.
    let mut sent = sent.strip_prefix(PREFACE).unwrap();
    let mut kinds = Vec::new();
    while !sent.is_empty() {
        let next = Frame::read(&mut sent).unwrap();
        if next.kind == HEADERS {
            assert_eq!(next.flags, END | END_HEADERS);
            let fields = Decoder::default().decode(next.content().unwrap()).unwrap();
            let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
            let fields: Vec<_> = fields.iter().map(|(n, v)| (text(n), text(v))).collect();
            let fields: Vec<_> = fields.iter().map(|(n, v)| (&n[..], &v[..])).collect();
            assert_eq!(
                fields,
                [
                    (":method", "GET"),
                    (":scheme", "https"),
                    (":authority", "h"),
                    (":path", "/a"),
                    ("x-own", "yes")
                ]
            );
        }
        kinds.push((next.kind, next.flags & END));
    }
    let want = [
        (SETTINGS, 0),
        (WINDOW_UPDATE, 0),
        (HEADERS, 1),
        (SETTINGS, 1),
        (PING, 1),
    ];
    assert_eq!(kinds, want);
}

#[test]
fn broken_servers() {
    let head = block(&[(":status", "200")]);
    let long = block(&[(":status", "200"), ("content-length", "3")]);
    let open = (HEADERS, END_HEADERS, 1, &head[..]);
    let ended = (DATA, END, 1, &b"abcd"[..]);
    let protocol = |frames: &[(u8, u8, u32, &[u8])]| {
        let fault = fault(server(frames));
        assert!(matches!(fault, Fault::Protocol(_)), "{fault}");
    };
    protocol(&[(HEADERS, END_HEADERS, 1, &long), ended]);
    protocol(&[(HEADERS, END_HEADERS, 1, &long), (DATA, END, 1, b"ab")]);
    protocol(&[ended]);
    protocol(&[(HEADERS, END_HEADERS, 3, &head)]);
    protocol(&[(PUSH_PROMISE, END_HEADERS, 1, &[0; 4]), open]);
    protocol(&[(HEADERS, 0, 1, &head), ended]);
    protocol(&[open, (DATA, PADDED, 1, b"\x05ab")]);
    protocol(&[(SETTINGS, 0, 0, &[0, 4, 255, 255, 255, 255]), open]);
    protocol(&[(SETTINGS, 0, 0, &[0, 2, 0, 0, 0, 1]), open]);
    protocol(&[(WINDOW_UPDATE, 0, 0, &[127, 255, 255, 255]), open]);
    protocol(&[(WINDOW_UPDATE, 0, 1, &[0; 4]), open]);
    // Without a limit, these would keep a client busy for good.
    let start = (HEADERS, 0, 1, &head[..]);
    let full = [0; FRAME];
    protocol(&[(PING, 0, 0, &full[..8]); IDLE + 1]);
    for (first, next, count) in [
        (open, (DATA, 0, 1, &full[..0]), IDLE + 1),
        (start, (CONTINUATION, 0, 1, &full[..0]), IDLE + 1),
        (start, (CONTINUATION, 0, 1, &full[..]), 4),
    ] {
        protocol(&[vec![first], vec![next; count]].concat());
    }
    for fields in [
        &[(":status", "101")][..],
        &[(":status", "20")],
        &[(":status", "")],
        &[("", "")],
        &[("x-a", "b"), (":status", "200")],
        &[(":status", "200"), ("X-A", "b")],
        &[(":status", "200"), ("x-a", "b\r\nx-c: d")],
        &[(":status", "200"), ("transfer-encoding", "chunked")],
        &[(":status", "200"), ("content-length", "+4")],
    ] {
        protocol(&[(HEADERS, END_HEADERS, 1, &block(fields)), ended]);
    }
    // One that has no HTTP/2 at all.
    let error = fault(b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec());
    assert!(matches!(error, Fault::Protocol(_)));
    let reset = [open, (RST_STREAM, 0, 1, &[0, 0, 0, 13])];
    assert_eq!(fault(server(&reset)), Fault::Stream(1, 13));
    assert!(fault(server(&reset)).older());
    let refused = [(GOAWAY, 0, 0, &[0, 0, 0, 0, 0, 0, 0, 11][..])];
    assert_eq!(fault(server(&refused)), Fault::Refused(1));
    let refused = [(RST_STREAM, 0, 1, &[0, 0, 0, 7][..])];
    assert_eq!(fault(server(&refused)), Fault::Refused(1));
    // The server may have done something with this one, so the code of its
    // goodbye does not ask for another try, and the reply can still come.
    let ended = (DATA, END, 1, &b"yes"[..]);
    let goodbye = (GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 13][..]);
    assert_eq!(fetch(server(&[goodbye, open, ended])).unwrap().1, b"yes");
    let error = fetch(server(&[goodbye])).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    let later = (GOAWAY, 0, 0, &[0, 0, 0, 0, 0, 0, 0, 13][..]);
    assert!(fault(server(&[later])).older());
    let reset = [(RST_STREAM, 0, 1, &[0, 0, 0, 2][..])];
    assert_eq!(fault(server(&reset)), Fault::Stream(1, 2));
    // Nothing says that this reply is complete.
    let quiet = (RST_STREAM, 0, 1, &[0; 4][..]);
    for frames in [
        &[open, (DATA, 0, 1, b"ab"), quiet][..],
        &[open, quiet],
        &[quiet],
    ] {
        assert_eq!(fault(server(frames)), Fault::Stream(1, 0));
    }
    let error = fetch(server(&[open, (DATA, 0, 1, b"ab")])).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

#[test]
fn a_body_waits_for_the_window() {
    let body = vec![7; 200_000];
    // The first window has 65,535 bytes. This one adds to both, and the
    // second change of the settings takes some of the stream's away again.
    let grown = [0, 4, 0, 3, 0, 0];
    let more = 200_000u32.to_be_bytes();
    let script = server(&[
        (SETTINGS, 0, 0, &grown),
        (WINDOW_UPDATE, 0, 0, &more),
        (SETTINGS, 0, 0, &[0, 4, 0, 0, 0, 1]),
        (WINDOW_UPDATE, 0, 1, &more),
        (HEADERS, END | END_HEADERS, 1, &block(&[(":status", "204")])),
    ]);
    let script = Script::new(script);
    let mut exchange = script.exchange();
    exchange.ask(ASK, false, true).unwrap();
    exchange.send(&body).unwrap();
    let mut head = Vec::new();
    let reply = Response::read_two(&mut BufReader::new(&mut exchange), false, &mut head).unwrap();
    assert_eq!((reply.status, reply.version), (204, "2"));
    let sent = &exchange.mux.io.1;
    let mut sent = sent.strip_prefix(PREFACE).unwrap();
    let (mut total, mut ended) = (0, false);
    while !sent.is_empty() {
        let next = Frame::read(&mut sent).unwrap();
        if next.kind == DATA {
            assert!(!ended);
            total += next.payload.len();
            ended = next.flags & END != 0;
        }
    }
    assert_eq!((total, ended), (body.len(), true));
}

/// A server that sends each part of the body back, and takes more of it only
/// after that. Once neither side can go on, there is nothing to read.
#[derive(Default)]
struct Echo {
    got: Vec<u8>,
    out: io::Cursor<Vec<u8>>,
    /// The part that waits for the client's window, and the end of the body.
    held: Vec<u8>,
    ended: bool,
    connection: i64,
    stream: i64,
    /// It would take the whole body at once, but stops reading while more
    /// than this waits for the client.
    most: Option<usize>,
}
impl Echo {
    fn take(&mut self, next: Frame) {
        let mut out = Vec::new();
        let number = || i64::from(u32::from_be_bytes(next.payload[..4].try_into().unwrap()));
        match next.kind {
            SETTINGS if next.flags & END == 0 && self.most.is_some() => {
                frame(&mut out, SETTINGS, 0, 0, &[0, 4, 127, 255, 255, 255]);
                frame(&mut out, WINDOW_UPDATE, 0, 0, &[127, 255, 0, 0]);
            }
            SETTINGS if next.flags & END == 0 => frame(&mut out, SETTINGS, 0, 0, &[]),
            HEADERS => {
                self.stream = WINDOW;
                headers(&mut out, 1, &block(&[(":status", "200")]), false);
            }
            WINDOW_UPDATE if next.stream == 0 => self.connection += number(),
            WINDOW_UPDATE => self.stream += number(),
            DATA => {
                self.held.extend(&next.payload);
                self.ended = next.flags & END != 0;
            }
            _ => {}
        }
        let room = self.connection.min(self.stream).max(0) as usize;
        let ready: Vec<u8> = self.held.drain(..room.min(self.held.len())).collect();
        self.connection -= ready.len() as i64;
        self.stream -= ready.len() as i64;
        for part in ready.chunks(FRAME) {
            frame(&mut out, DATA, 0, 1, part);
            if self.most.is_some() {
                continue;
            }
            let more = (part.len() as u32).to_be_bytes();
            frame(&mut out, WINDOW_UPDATE, 0, 0, &more);
            frame(&mut out, WINDOW_UPDATE, 0, 1, &more);
        }
        if self.ended && self.held.is_empty() {
            self.ended = false;
            frame(&mut out, DATA, END, 1, &[]);
        }
        self.out.get_mut().extend(out);
    }
}
impl Read for Echo {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.out.read(out)? {
            0 => Err(io::ErrorKind::WouldBlock.into()),
            n => Ok(n),
        }
    }
}
impl Write for Echo {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let waiting = self.out.get_ref().len() - self.out.position() as usize;
        assert!(self.most.is_none_or(|most| waiting <= most));
        self.got.extend(data);
        if self.got.starts_with(PREFACE) {
            self.got.drain(..PREFACE.len());
            self.connection = FIRST_WINDOW;
        }
        while let Ok(next) = Frame::read(&mut &self.got[..]) {
            self.got.drain(..9 + next.payload.len());
            self.take(next);
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_body_goes_out_while_its_reply_comes_in() {
    // More than both windows of the client.
    let body: Vec<u8> = (0..3 * WINDOW as usize).map(|n| (n / 999) as u8).collect();
    for most in [None, Some(2 * FRAME)] {
        let echo = Echo {
            most,
            ..Echo::default()
        };
        let mut exchange = Exchange::new(echo, Rc::default());
        exchange.ask(ASK, false, true).unwrap();
        exchange.send(&body).unwrap();
        let mut input = BufReader::new(exchange);
        let reply = Response::read_two(&mut input, false, &mut Vec::new()).unwrap();
        let mut back = Vec::new();
        reply.copy_body(&mut input, &mut back).unwrap();
        assert!(back == body);
        assert!(input.get_ref().idle());
    }
}

/// A server that always has more of its reply, until it has the whole body.
#[derive(Default)]
struct Flood {
    got: Vec<u8>,
    out: io::Cursor<Vec<u8>>,
    left: usize,
    /// Frames since the last part of the body.
    ahead: usize,
}
impl Read for Flood {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.out.position() == self.out.get_ref().len() as u64 {
            self.ahead += 1;
            assert!(self.ahead < 10, "the body waits for the reply");
            let mut next = Vec::new();
            let end = if self.left == 0 { END } else { 0 };
            frame(&mut next, DATA, end, 1, &[7; 99]);
            self.out = io::Cursor::new(next);
        }
        self.out.read(out)
    }
}
impl Write for Flood {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.got.extend(data);
        if self.got.starts_with(PREFACE) {
            self.got.drain(..PREFACE.len());
        }
        while let Ok(next) = Frame::read(&mut &self.got[..]) {
            self.got.drain(..9 + next.payload.len());
            if next.kind == DATA {
                self.left -= next.payload.len();
                self.ahead = 0;
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_reply_without_a_pause_leaves_room_for_the_body() {
    let body = vec![7; 1 << 20];
    let mut first = Vec::new();
    frame(&mut first, SETTINGS, 0, 0, &[0, 4, 127, 255, 255, 255]);
    frame(&mut first, WINDOW_UPDATE, 0, 0, &[127, 255, 0, 0]);
    headers(&mut first, 1, &block(&[(":status", "200")]), false);
    let flood = Flood {
        out: io::Cursor::new(first),
        left: body.len(),
        ..Flood::default()
    };
    let mut exchange = Exchange::new(flood, Rc::default());
    exchange.ask(ASK, false, true).unwrap();
    exchange.send(&body).unwrap();
    io::copy(&mut exchange, &mut io::sink()).unwrap();
    assert_eq!(exchange.mux.io.left, 0);
    assert!(exchange.idle());
}

/// A server that has interim replies without end, and takes one byte of the
/// body after each hundred.
#[test]
fn interim_replies_end() {
    let hint = block(&[(":status", "103"), ("link", &"x".repeat(100))]);
    let mut frames = Vec::new();
    for _ in 0..100 {
        frames.extend([(HEADERS, END_HEADERS, 1, &hint[..]); 100]);
        frames.push((WINDOW_UPDATE, 0, 0, &[0, 0, 0, 1]));
        frames.push((WINDOW_UPDATE, 0, 1, &[0, 0, 0, 1]));
    }
    let mut exchange = Script::new(server(&frames)).exchange();
    exchange.ask(ASK, false, true).unwrap();
    exchange.send(&[7; 70_000]).unwrap();
    let error = exchange.read_to_end(&mut Vec::new());
    let fault = Fault::of(&error.unwrap_err());
    assert_eq!(fault, Some(Fault::Protocol("too many interim replies")));
    assert!(exchange.out.capacity() < 4 * INTERIM);
}

#[test]
fn a_server_can_decline_the_rest_of_a_body() {
    let head = block(&[(":status", "200"), ("content-length", "2")]);
    let open = (HEADERS, END_HEADERS, 1, &head[..]);
    let enough = (RST_STREAM, 0, 1, &[0; 4][..]);
    for (part, kind) in [
        (&b"ab"[..], None),
        (b"a", Some(io::ErrorKind::UnexpectedEof)),
    ] {
        let script = server(&[open, (DATA, 0, 1, part), enough]);
        let mut exchange = Script::new(script).exchange();
        exchange.ask(ASK, false, true).unwrap();
        exchange.send(&[7; 100_000]).unwrap();
        let mut out = Vec::new();
        Read::by_ref(&mut exchange)
            .take(1)
            .read_to_end(&mut out)
            .unwrap();
        let result = exchange.read_to_end(&mut out);
        assert_eq!(result.err().map(|e| e.kind()), kind);
        assert_eq!(exchange.idle(), kind.is_none());
    }
}

#[test]
fn requests_share_a_connection() {
    let head = block(&[(":status", "200"), ("content-length", "2")]);
    let script = server(&[
        (HEADERS, END_HEADERS, 1, &head),
        (DATA, END, 1, b"ab"),
        // These still belong to the first request.
        (WINDOW_UPDATE, 0, 1, &[0, 0, 0, 9]),
        (RST_STREAM, 0, 1, &[0; 4]),
        (HEADERS, END_HEADERS, 3, &head),
        (GOAWAY, 0, 0, &[0, 0, 0, 3, 0, 0, 0, 0]),
        (DATA, END, 3, b"cd"),
    ]);
    let script = Script::new(script);
    let mut input = BufReader::new(script.exchange());
    input.get_mut().ask(ASK, true, false).unwrap();
    let read = |input: &mut BufReader<Exchange<Script>>| {
        let mut body = Vec::new();
        let reply = Response::read_two(input, false, &mut Vec::new()).unwrap();
        reply.copy_body(input, &mut body).unwrap();
        body
    };
    assert_eq!(read(&mut input), b"ab");
    assert!(input.get_ref().idle());
    input.get_mut().ask(ASK, true, false).unwrap();
    assert!(!input.get_ref().idle());
    assert_eq!(read(&mut input), b"cd");
    // The server said that it is leaving.
    assert!(!input.get_ref().idle());
    assert!(input.get_mut().ask(ASK, true, false).is_err());
}

#[test]
fn an_upgrade_carries_the_settings() {
    assert_eq!(upgrade_field(), "AAIAAAAAAAQAoAAAAAYAAQAA");
}

/// The reply of a proxy gives a length that means nothing for a tunnel, and a
/// write waits for the window that the proxy gives.
#[test]
fn a_tunnel_carries_both_ways() {
    let head = block(&[(":status", "200"), ("content-length", "4")]);
    let small = [0, 4, 0, 0, 0, 3];
    let frames = [
        (SETTINGS, 0, 0, &small[..]),
        (HEADERS, END_HEADERS, 1, &head),
        (DATA, 0, 1, b"early"),
        (WINDOW_UPDATE, 0, 1, &[0, 0, 0, 9]),
        (DATA, END, 1, b" and late"),
    ];
    let mut told = Vec::new();
    let ask = b"CONNECT h:1 HTTP/1.1\r\nHost: h:1\r\nX-Own: yes\r\n\r\n";
    let script = Script::new(server(&frames));
    let (mut tunnel, reply) = Tunnel::open(script, ask, &mut told).unwrap();
    assert!(reply.status == 200 && told.starts_with(b"HTTP/2 200"));
    tunnel.write_all(b"hello").unwrap();
    let mut text = String::new();
    tunnel.read_to_string(&mut text).unwrap();
    assert_eq!(text, "early and late");
    let sent = &tunnel.mux.io.1;
    let mut sent = &sent[PREFACE.len()..];
    let (mut fields, mut data) = (Vec::new(), Vec::new());
    while let Ok(next) = Frame::read(&mut sent) {
        match next.kind {
            HEADERS => fields = Decoder::default().decode(&next.payload).unwrap(),
            DATA => data.push(next.payload),
            _ => {}
        }
    }
    let fields: Vec<_> = fields.iter().map(|(name, _)| &name[..]).collect();
    assert_eq!(fields, [&b":method"[..], b":authority", b"x-own"]);
    assert_eq!(data, [&b"hel"[..], b"lo"]);
}
/// A server can reply and go before it has the whole body. What it said is
/// still there after a write that no one takes, and then the error.
#[test]
fn a_tunnel_keeps_an_early_reply() {
    let head = block(&[(":status", "200")]);
    let small = [0, 4, 0, 0, 0, 3];
    let ends: [(u8, u8, &[u8]); 2] = [(DATA, END, b""), (RST_STREAM, 0, &[0, 0, 0, 8])];
    for (kind, flags, payload) in ends {
        let frames = [
            (SETTINGS, 0, 0, &small[..]),
            (HEADERS, END_HEADERS, 1, &head),
            (DATA, 0, 1, b"early"),
            (kind, flags, 1, payload),
        ];
        let ask = b"CONNECT h:1 HTTP/1.1\r\nHost: h:1\r\n\r\n";
        let script = Script::new(server(&frames));
        let (mut tunnel, _) = Tunnel::open(script, ask, &mut Vec::new()).unwrap();
        tunnel.write_all(b"a body that is too long").unwrap();
        tunnel.write_all(b"and more").unwrap();
        let mut text = Vec::new();
        let end = tunnel.read_to_end(&mut text);
        assert_eq!((&text[..], end.is_ok()), (&b"early"[..], kind == DATA));
    }
}
/// The reference's answers, from its -v.
#[test]
fn a_target_names_the_server() {
    for (target, want) in [
        ("http://h/a?b", "http h /a?b"),
        ("http://h:81?a=1", "http h:81 /?a=1"),
        ("http://h", "http h /"),
        ("https://h/a?b#c", "https h /a?b"),
        ("/a?u=http://h/", "https own /a?u=http://h/"),
        ("*", "https own *"),
    ] {
        let request = format!("GET {target} HTTP/1.1\r\nHost: own\r\nX-A:b\r\nTE: gzip\r\n\r\n");
        let fields = fields(request.as_bytes(), true).unwrap();
        let text = |(name, value): &hpack::Field| {
            let text = [&name[..], b"=", value].concat();
            String::from_utf8(text).unwrap()
        };
        let fields: Vec<_> = fields.iter().map(text).collect();
        let [scheme, server, path] = want.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{want}");
        };
        let want = [
            ":method=GET".to_owned(),
            format!(":scheme={scheme}"),
            format!(":authority={server}"),
            format!(":path={path}"),
            "x-a=b".to_owned(),
        ];
        assert_eq!(fields, want);
    }
}

/// The kinds, the streams, and the payloads of what a client sent.
fn sent(mut bytes: &[u8]) -> Vec<(u8, u32, Vec<u8>)> {
    bytes = bytes.strip_prefix(PREFACE).unwrap_or(bytes);
    let mut all = Vec::new();
    while let Ok(next) = Frame::read(&mut bytes) {
        all.push((next.kind, next.stream, next.payload));
    }
    all
}
/// Take all that the server has.
fn drain(mux: &mut Mux<Script>) -> Option<Fault> {
    loop {
        if let Err(error) = mux.turn() {
            return Fault::of(&error);
        }
    }
}
/// A reply up to its end or its fault.
fn whole(mux: &mut Mux<Script>, id: u32) -> (String, Option<Fault>) {
    let mut text = Vec::new();
    loop {
        let mut part = Vec::new();
        let got = mux.read(id, &mut part);
        text.extend(part);
        match got {
            Ok(Got::Bytes) => {}
            got => {
                let fault = got.err().map(|e| Fault::of(&e).unwrap());
                return (String::from_utf8(text).unwrap(), fault);
            }
        }
    }
}

/// What goes wrong with one reply does not change the others, and what comes
/// for a stream that this side gave up still counts for the compression.
#[test]
fn replies_at_the_same_time() {
    let ok = block(&[(":status", "200")]);
    let long = block(&[(":status", "200"), ("content-length", "9")]);
    // A literal field that goes to the table, and then its index there.
    let new = b"\x88\x40\x01x\x01y";
    let known = b"\x88\xbe";
    let mut mux = Mux::new(Script::new(server(&[
        (HEADERS, END_HEADERS, 5, &ok),
        (HEADERS, END_HEADERS, 1, &ok),
        (DATA, 0, 5, b"five"),
        (HEADERS, END_HEADERS, 3, &long),
        (DATA, END, 3, b"short"),
        (HEADERS, END_HEADERS, 7, new),
        (DATA, 0, 7, b"seven"),
        (RST_STREAM, 0, 9, &[0, 0, 0, 2]),
        (DATA, END, 3, b"late"),
        (HEADERS, END_HEADERS, 11, known),
        (DATA, END, 1, b"one"),
        (DATA, END, 11, b"eleven"),
        (DATA, END, 5, b" and more"),
    ])));
    let mut numbers = Vec::new();
    for _ in 0..6 {
        let tell = |id| numbers.push(id);
        mux.ask(ASK, true, false, tell).unwrap();
    }
    assert_eq!(numbers, [1, 3, 5, 7, 9, 11]);
    mux.leave(7);
    assert_eq!(drain(&mut mux), None);
    let head = "HTTP/2 200 \r\n";
    assert_eq!(whole(&mut mux, 1), (format!("{head}\r\none"), None));
    let broken = Fault::Protocol("a body of another length");
    let (text, fault) = whole(&mut mux, 3);
    assert_eq!((text.ends_with("short"), fault), (true, Some(broken)));
    assert_eq!(
        whole(&mut mux, 5),
        (format!("{head}\r\nfive and more"), None)
    );
    let reset = Fault::Stream(9, 2);
    assert_eq!(whole(&mut mux, 9), (String::new(), Some(reset)));
    assert_eq!(
        whole(&mut mux, 11),
        (format!("{head}x: y\r\n\r\neleven"), None)
    );
    let resets: Vec<_> = sent(&mux.io.1)
        .into_iter()
        .filter(|(kind, ..)| *kind == RST_STREAM)
        .map(|(_, id, code)| (id, code[3]))
        .collect();
    assert_eq!(resets, [(7, 8), (3, 1)]);
}

/// The server says how many streams it takes, and when it takes no more.
#[test]
fn a_server_limits_the_streams() {
    let ok = block(&[(":status", "200")]);
    let mut mux = Mux::new(Script::new(server(&[
        (SETTINGS, 0, 0, &[0, 3, 0, 0, 0, 2]),
        (HEADERS, END | END_HEADERS, 1, &ok),
        (GOAWAY, 0, 0, &[0, 0, 0, 3, 0, 0, 0, 0]),
        (HEADERS, END | END_HEADERS, 3, &ok),
    ])));
    mux.ask(ASK, true, false, |_| ()).unwrap();
    assert!(!mux.settled());
    while !mux.ready(1) {
        mux.turn().unwrap();
    }
    assert!(mux.settled() && mux.open());
    mux.ask(ASK, true, false, |_| ()).unwrap();
    assert!(!mux.open() && mux.lasts());
    assert!(mux.ask(ASK, true, false, |_| ()).is_err());
    mux.leave(1);
    // The server does not see this one before it leaves.
    mux.ask(ASK, true, false, |_| ()).unwrap();
    drain(&mut mux);
    assert_eq!(whole(&mut mux, 3).1, None);
    assert_eq!(whole(&mut mux, 5).1, Some(Fault::Refused(5)));
    assert!(!mux.lasts() && !mux.open());
}

/// A reply that no one reads does not hold up another one.
#[test]
fn each_reply_has_a_window_of_its_own() {
    let ok = block(&[(":status", "200")]);
    let full = [7; FRAME];
    let count = WINDOW as usize / FRAME;
    let mut frames = vec![(HEADERS, END_HEADERS, 1, &ok[..])];
    frames.extend(vec![(DATA, 0, 1, &full[..]); count]);
    frames.push((HEADERS, END_HEADERS, 3, &ok));
    frames.extend(vec![(DATA, 0, 3, &full[..]); count]);
    let mut mux = Mux::new(Script::new(server(&frames)));
    mux.ask(ASK, true, false, |_| ()).unwrap();
    mux.ask(ASK, true, false, |_| ()).unwrap();
    assert_eq!(drain(&mut mux), None);
    let grants = |mux: &Mux<Script>, id| {
        let own = sent(&mux.io.1);
        let own = own
            .iter()
            .filter(|(kind, of, _)| (*kind, *of) == (WINDOW_UPDATE, id));
        own.count()
    };
    // The first is a part of the opening.
    assert_eq!((grants(&mux, 0), grants(&mux, 1)), (5, 0));
    let mut out = Vec::new();
    assert_eq!(mux.read(1, &mut out).unwrap(), Got::Bytes);
    mux.flush().unwrap();
    assert!(out.len() > WINDOW as usize && grants(&mux, 1) == 1);
    // The next byte for the other one is too much.
    let mut one = Vec::new();
    frame(&mut one, DATA, 0, 3, b"a");
    mux.io.0 = io::Cursor::new(one);
    drain(&mut mux);
    let fault = Fault::Protocol("the server exceeded the window");
    assert!(mux.read(3, &mut Vec::new()).is_ok());
    let error = mux.read(3, &mut Vec::new()).unwrap_err();
    assert_eq!(Fault::of(&error), Some(fault));
}

#[test]
fn damaged_frames() {
    let head = block(&[(":status", "200"), ("content-length", "4"), ("x-a", "b")]);
    let trailer = block(&[("x-sum", "1")]);
    let padded = [&[2, 0, 0, 0, 0, 9][..], &head[..3], &[0, 0]].concat();
    let good = [
        server(&[
            (PING, 0, 0, b"12345678"),
            (WINDOW_UPDATE, 0, 0, &[0, 0, 1, 0]),
            (HEADERS, PADDED | PRIORITIZED, 1, &padded),
            (CONTINUATION, END_HEADERS, 1, &head[3..]),
            (DATA, PADDED, 1, b"\x01ab\0"),
            (0xbe, 0, 7, b"of an extension"),
            (GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]),
            (DATA, 0, 1, b"cd"),
            (HEADERS, END | END_HEADERS, 1, &trailer),
        ]),
        server(&[
            (SETTINGS, 0, 0, &[0, 4, 0, 1, 0, 0, 0, 3, 0, 0, 0, 100]),
            (HEADERS, END_HEADERS, 1, &block(&[(":status", "103")])),
            (HEADERS, END_HEADERS, 1, &block(&[(":status", "200")])),
            (DATA, 0, 1, &[b'a'; 300]),
            (WINDOW_UPDATE, 0, 1, &[0, 0, 1, 0]),
            (RST_STREAM, 0, 1, &[0; 4]),
        ]),
    ];
    bu_damage::run("frames", 800, 1 << 20, &good, |bytes| {
        let _ = fetch(bytes.to_vec());
        // The reply to a request with a body, among others.
        let mut mux = Mux::new(Script::new(bytes.to_vec()));
        let ids = [false, true, false].map(|body| mux.ask(ASK, true, body, |_| ()).unwrap());
        for _ in 0..100 {
            if let Some(room) = mux.room(ids[1]) {
                mux.part(ids[1], &[0; 99][..room.min(99)]);
            }
            for id in ids {
                let _ = mux.read(id, &mut Vec::new());
            }
            if mux.flush().is_err() || !mux.turn().unwrap_or(false) {
                break;
            }
        }
    });
}

/// Frames that could not go out end the connection, after what the server said
/// before.
#[test]
fn a_connection_that_takes_nothing_ends() {
    struct Full(Script);
    impl Read for Full {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(io::ErrorKind::WouldBlock.into()),
                n => Ok(n),
            }
        }
    }
    impl Write for Full {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            match self.0 .1.is_empty() {
                true => self.0.write(buf),
                false => Err(io::ErrorKind::StorageFull.into()),
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let ok = block(&[(":status", "200")]);
    let script = Script::new(server(&[(HEADERS, END | END_HEADERS, 1, &ok)]));
    let mut mux = Mux::new(Full(script));
    mux.ask(ASK, true, false, |_| ()).unwrap();
    mux.flush().unwrap();
    mux.ask(ASK, true, false, |_| ()).unwrap();
    assert!(mux.flush().is_err() && !mux.lasts());
    while !mux.ready(1) {
        assert!(mux.turn().unwrap());
    }
    let error = mux.turn().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
}
