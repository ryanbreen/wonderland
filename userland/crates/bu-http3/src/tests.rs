use super::control::Peer;
use super::fixture::{parse, Server};
use super::frames::IDLE;
use super::*;
use bu_quic::server::Host;
use bu_quic::Connection;
use bu_quic::Read as Part;
use bu_tls::fixture::{self, Site};
use bu_tls::quic::Client;
use bu_tls::{Authorities, Settings, Trust};
use std::io::Read;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Instant;

/// A network without losses.
struct Pipe(Sender<Vec<u8>>, Receiver<Vec<u8>>);
impl Wire for Pipe {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        // Who left does not need it.
        _ = self.0.send(datagram.to_vec());
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        const PATIENCE: Duration = Duration::from_secs(20);
        match self.1.recv_timeout(wait.min(PATIENCE)) {
            Ok(data) => {
                buffer[..data.len()].copy_from_slice(&data);
                Ok(Some(data.len()))
            }
            Err(RecvTimeoutError::Timeout) if wait < PATIENCE => Ok(None),
            Err(_) => Err(io::ErrorKind::TimedOut.into()),
        }
    }
}
/// One request after another over a connection, as a client without threads
/// makes them.
struct Exchange {
    mux: Mux<Pipe>,
    id: u64,
    rest: Vec<u8>,
    out: Vec<u8>,
    at: usize,
}
const LONG: Duration = Duration::from_secs(3600);
impl Exchange {
    fn trailer(&mut self) -> Vec<u8> {
        self.mux.trailer(self.id)
    }
    fn alive(&mut self) -> bool {
        self.mux.fresh() && self.mux.turn(Duration::ZERO).is_ok() && self.mux.open()
    }
    fn ask(&mut self, request: &[u8], body: bool) -> io::Result<()> {
        self.mux.leave(self.id);
        while !self.mux.open() {
            self.mux.turn(LONG)?;
        }
        self.id = self.mux.ask(request, body, |_| ())?;
        self.mux.flush()
    }
    /// Send a part of the body, and tell whether that was possible.
    fn feed(&mut self) -> io::Result<bool> {
        let room = self.mux.room(self.id).unwrap_or(0);
        let size = room.min(65536).min(self.rest.len());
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
    fn send(&mut self, body: &[u8]) {
        self.rest = body.to_vec();
    }
}
impl io::Read for Exchange {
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
            // What came with the handshake is here already.
            let mut result = self.mux.turn(Duration::ZERO);
            if !(fed || self.mux.ready(self.id) || result.is_err()) {
                result = self.mux.turn(LONG);
            }
            if !self.mux.ready(self.id) {
                result?;
            }
        }
        let n = (&self.out[self.at..]).read(buf)?;
        self.at += n;
        Ok(n)
    }
}

/// Connect to a server that does this after its handshake.
fn meet(serve: impl FnOnce(Server<Pipe>) + Send + 'static) -> io::Result<Exchange> {
    greet(false, serve)
}
/// One that can give up after a second without a packet.
fn greet(
    is_brief: bool,
    serve: impl FnOnce(Server<Pipe>) + Send + 'static,
) -> io::Result<Exchange> {
    let ((to_server, server_in), (to_client, client_in)) = (channel(), channel());
    thread::spawn(move || {
        let mut site = Site::default();
        site.protocols = &[NAME];
        let wire = Pipe(to_client, server_in);
        let mut host = Host::for_tests();
        if is_brief {
            host.limits.idle = Duration::from_secs(1);
        }
        if let Ok(server) = Server::accept(wire, &site, &host) {
            serve(server);
        }
    });
    let roots = Authorities::read(&fixture::identity()).unwrap();
    let settings = Settings {
        trust: Trust::Only(&roots),
        protocols: &[NAME],
        ..Settings::default()
    };
    let connection = Connection::start(Instant::now())?;
    let (tls, events) = Client::start(b"localhost", settings, &connection.parameters())?;
    let wire = Pipe(to_server, client_in);
    let mut end = Endpoint::new(wire, tls, connection, events);
    end.meet()?;
    Ok(Exchange {
        mux: Mux::new(end.with(|wire| wire, Client::settled))?,
        id: 0,
        rest: Vec::new(),
        out: Vec::new(),
        at: 0,
    })
}
fn text(count: usize) -> Vec<u8> {
    (0..count).map(|i| (i * 31 % 251) as u8).collect()
}
const GET: &[u8] = b"GET /a HTTP/1.1\r\nHost: b\r\nTE: x\r\nCookie: c\r\n\r\n";
const POST: &[u8] = b"POST /a HTTP/1.1\r\nHost: b\r\n\r\n";

#[test]
fn requests_share_a_connection() {
    let mut own = meet(|mut server| {
        server.settle(&[(1, 4096), (0x21, 7)]);
        // A stream of a kind that no one knows.
        server.stream(b"\x40\x21what");
        let request = server.request().unwrap();
        let names = [":method", ":scheme", ":authority", ":path", "cookie", "te"];
        let fields = names.map(|name| request.field(name));
        let want = [&b"GET"[..], b"https", b"b", b"/a", b"c"].map(Some);
        assert_eq!((&fields[..5], fields[5]), (&want[..], None));
        server.header(request.stream, &[(":status", "103"), ("link", "x")]);
        server.header(
            request.stream,
            &[(":status", "200"), ("content-length", "5")],
        );
        server.body(request.stream, b"he").unwrap();
        // A frame of a kind that no one knows.
        server.end.connection.write(request.stream, b"\x21\x03abc");
        server.body(request.stream, b"llo").unwrap();
        server.header(request.stream, &[("after", "all")]);
        server.finish(request.stream);
        let request = server.request().unwrap();
        assert_eq!(request.body, text(3_000_000));
        server.header(request.stream, &[(":status", "200")]);
        for part in text(1_000_000).chunks(100_000) {
            server.body(request.stream, part).unwrap();
        }
        server.finish(request.stream);
        let request = server.request().unwrap();
        let length = [(":status", "200"), ("content-length", "9")];
        server.header(request.stream, &length);
        server.finish(request.stream);
        // This one has less than it promises.
        let request = server.request().unwrap();
        server.header(request.stream, &length);
        server.body(request.stream, b"part").unwrap();
        server.finish(request.stream);
        server.linger();
    })
    .unwrap();
    own.ask(GET, false).unwrap();
    let mut reply = Vec::new();
    own.read_to_end(&mut reply).unwrap();
    let want = "HTTP/3 103 \r\nlink: x\r\n\r\nHTTP/3 200 \r\ncontent-length: 5\r\n\r\nhello";
    assert_eq!(String::from_utf8(reply).unwrap(), want);
    assert_eq!(own.trailer(), b"after: all\r\n");
    assert!(own.alive());
    own.ask(POST, true).unwrap();
    assert_eq!(own.id, 4);
    own.send(&text(3_000_000));
    let mut reply = Vec::new();
    own.read_to_end(&mut reply).unwrap();
    assert!(reply == [b"HTTP/3 200 \r\n\r\n", &text(1_000_000)[..]].concat());
    // The length of a reply to HEAD says nothing about this one.
    own.ask(b"HEAD /a HTTP/1.1\r\nHost: b\r\n\r\n", false)
        .unwrap();
    let mut reply = Vec::new();
    own.read_to_end(&mut reply).unwrap();
    assert!(reply.ends_with(b"content-length: 9\r\n\r\n"));
    assert!(own.trailer().is_empty());
    own.ask(GET, false).unwrap();
    let error = own.read_to_end(&mut reply).unwrap_err();
    assert_eq!(Fault::of(&error), Some(Fault::Cut));
    assert!(reply.ends_with(b"\r\n\r\npart"));
}

/// A reply can come before the end of the body, whose rest goes out only if
/// the server wants it.
#[test]
fn replies_during_a_body() {
    for refuses in [false, true] {
        let mut own = meet(move |mut server| {
            server.settle(&[]);
            let stream = server.start().unwrap();
            server.header(stream, &[(":status", "200")]);
            server.body(stream, b"part").unwrap();
            let mut body = Vec::new();
            if refuses {
                server.end.connection.stop_stream(stream, code::NO_ERROR);
            } else {
                while server.end.connection.read(stream, &mut body) != Part::End {
                    server.end.pump(Duration::from_secs(1)).unwrap();
                }
                let request = Buffer { bytes: body, at: 0 };
                assert!(parse(stream, &request).body == text(3_000_000));
            }
            server.body(stream, b"rest").unwrap();
            server.finish(stream);
            let next = server.request().unwrap();
            server.header(next.stream, &[(":status", "204")]);
            server.finish(next.stream);
            server.linger();
        })
        .unwrap();
        own.ask(POST, true).unwrap();
        own.send(&text(3_000_000));
        let mut reply = Vec::new();
        own.read_to_end(&mut reply).unwrap();
        assert!(reply.ends_with(b"\r\n\r\npartrest"));
        own.ask(GET, false).unwrap();
        own.read_to_end(&mut reply).unwrap();
        assert!(reply.ends_with(b"HTTP/3 204 \r\n\r\n"));
    }
}

/// A reply counts when the connection ended right after it, or while this side
/// was away.
#[test]
fn the_last_reply_counts() {
    for is_brief in [false, true] {
        let (say, over) = channel();
        // The server stays until the client has read all.
        let (leave, stay) = channel::<()>();
        let mut own = greet(is_brief, move |mut server| {
            server.settle(&[]);
            let stream = server.start().unwrap();
            server.header(stream, &[(":status", "200")]);
            server.body(stream, b"all").unwrap();
            server.finish(stream);
            server.end.pump(Duration::ZERO).unwrap();
            if !is_brief {
                server.end.close(code::NO_ERROR, true);
            }
            say.send(()).unwrap();
            let _ = stay.recv();
        })
        .unwrap();
        own.ask(GET, false).unwrap();
        over.recv().unwrap();
        if is_brief {
            thread::sleep(Duration::from_millis(1200));
        }
        let mut reply = Vec::new();
        own.read_to_end(&mut reply).unwrap();
        assert_eq!(reply, b"HTTP/3 200 \r\n\r\nall");
        assert_eq!(own.alive(), is_brief);
        drop(leave);
    }
}

/// What a server can send on the stream of a request, and where that leads.
#[test]
fn broken_servers() {
    let head = |fields: &[(&str, &str)]| {
        let own = |text: &str| text.as_bytes().to_vec();
        let fields: Vec<_> = fields.iter().map(|(n, v)| (own(n), own(v))).collect();
        let mut out = Vec::new();
        frame(&mut out, HEADERS, &qpack::encode(pairs(&fields)));
        out
    };
    let ok = head(&[(":status", "200")]);
    let five = head(&[(":status", "200"), ("content-length", "5")]);
    let interim = head(&[(":status", "100")]);
    let after = head(&[("a", "b")]);
    let long = head(&[(":status", "103"), ("a", &"b".repeat(9000))]);
    for (bytes, code) in [
        (b"\x00\x01a".to_vec(), code::FRAME_UNEXPECTED),
        (b"\x04\x00".to_vec(), code::FRAME_UNEXPECTED),
        (b"\x05\x01a".to_vec(), code::ID),
        (b"\x01\x80\x01\x00\x01a".to_vec(), code::EXCESSIVE),
        (b"\x01\x02\x00\x80".to_vec(), code::QPACK_DECOMPRESSION),
        (b"\x01\x05a".to_vec(), code::FRAME),
        (Vec::new(), code::MESSAGE),
        (head(&[]), code::MESSAGE),
        (head(&[(":status", "101")]), code::MESSAGE),
        (head(&[(":status", "2000")]), code::MESSAGE),
        (head(&[("a", "b"), (":status", "200")]), code::MESSAGE),
        (head(&[(":status", "200"), ("A", "b")]), code::MESSAGE),
        (
            head(&[(":status", "200"), ("a", "b\r\nc: d")]),
            code::MESSAGE,
        ),
        (
            head(&[(":status", "200"), ("connection", "x")]),
            code::MESSAGE,
        ),
        ([&five[..], b"\x00\x06bodies"].concat(), code::MESSAGE),
        (
            [&ok[..], &after, b"\x00\x01a"].concat(),
            code::FRAME_UNEXPECTED,
        ),
        (interim.repeat(IDLE + 1), code::EXCESSIVE),
        (long.repeat(8), code::EXCESSIVE),
        (b"\x21\x00".repeat(IDLE + 1), code::EXCESSIVE),
    ] {
        let mut own = meet(move |mut server| {
            server.settle(&[]);
            let stream = server.start().unwrap();
            server.end.connection.write(stream, &bytes);
            server.finish(stream);
            server.linger();
            // A reply that makes no sense ends its stream alone (section 4.1.2).
            let code = match code {
                code::MESSAGE => code::NO_ERROR,
                code => code,
            };
            let want = bu_quic::Fault::Closed {
                code,
                application: true,
            };
            assert_eq!(server.end.connection.fault(), Some(want));
        })
        .unwrap();
        own.ask(GET, false).unwrap();
        let error = own.read_to_end(&mut Vec::new()).unwrap_err();
        let fault = Fault::of(&error);
        assert!(
            matches!(fault, Some(Fault::Protocol(got, _)) if got == code),
            "{error} {code:x}"
        );
    }
}

/// The same for the streams that a server opens.
#[test]
fn broken_control_streams() {
    for (streams, code) in [
        (vec![&b"\x00\x07\x01\x00"[..]], code::MISSING_SETTINGS),
        (vec![b"\x00\x04\x00\x04\x00"], code::FRAME_UNEXPECTED),
        (vec![b"\x00\x04\x02\x02\x00"], code::SETTINGS),
        (vec![b"\x00\x04\x04\x06\x05\x06\x05"], code::SETTINGS),
        (vec![b"\x00\x04\x01\x06"], code::FRAME),
        (vec![b"\x00\x04\x80\x01\x00\x00"], code::EXCESSIVE),
        (vec![b"\x00\x04\x00\x00\x00"], code::FRAME_UNEXPECTED),
        (vec![b"\x00\x04\x00\x03\x01\x00"], code::ID),
        (vec![b"\x00\x04\x00\x07\x01\x03"], code::ID),
        (vec![b"\x01\x00"], code::ID),
        (
            vec![b"\x00\x04\x00", b"\x00\x04\x00"],
            code::STREAM_CREATION,
        ),
        (vec![b"\x02\x3f\xff\xff\x7f"], code::QPACK_ENCODER),
    ] {
        let mut own = meet(move |mut server| {
            for start in streams {
                server.stream(start);
            }
            server.linger();
        })
        .unwrap();
        let result = own.ask(GET, false);
        let result = result.and_then(|()| own.read_to_end(&mut Vec::new()));
        let error = result.unwrap_err();
        let fault = Fault::of(&error);
        assert!(
            matches!(fault, Some(Fault::Protocol(got, _)) if got == code),
            "{error} {code:x}"
        );
    }
    // The end of a control stream is the end of everything.
    let mut own = meet(|mut server| {
        server.settle(&[]);
        server.finish(server.control);
        server.linger();
    })
    .unwrap();
    let result = own.ask(GET, false);
    let result = result.and_then(|()| own.read_to_end(&mut Vec::new()));
    let fault = Fault::of(&result.unwrap_err());
    assert!(matches!(
        fault,
        Some(Fault::Protocol(code::CLOSED_CRITICAL, _))
    ));
}

#[test]
fn requests_that_can_go_again() {
    // The server is leaving, and did not look at the request.
    let mut own = meet(|mut server| {
        server.settle(&[]);
        server.start().unwrap();
        server.end.connection.write(server.control, b"\x07\x01\x00");
        server.linger();
    })
    .unwrap();
    own.ask(GET, false).unwrap();
    let error = own.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(Fault::of(&error), Some(Fault::Refused(0)));
    for (code, want) in [
        (code::REJECTED, Fault::Refused(0)),
        (
            code::VERSION_FALLBACK,
            Fault::Stream(0, code::VERSION_FALLBACK),
        ),
    ] {
        let mut own = meet(move |mut server| {
            server.settle(&[]);
            let stream = server.start().unwrap();
            server.end.connection.reset_stream(stream, code);
            server.linger();
        })
        .unwrap();
        own.ask(GET, false).unwrap();
        let error = own.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(Fault::of(&error), Some(want));
        assert_eq!(want.older(), code == code::VERSION_FALLBACK);
    }
}

/// A header can come before the entries of the table that it names. What
/// follows it has to wait too, and not here.
#[test]
fn a_header_waits_for_the_table() {
    const BODY: usize = 12_000_000;
    let (say, sent) = channel();
    let mut own = meet(move |mut server| {
        // The kind of a stream can take more bytes than it needs.
        server.stream(b"\x40\x00\x04\x00");
        let stream = server.start().unwrap();
        let mut out = Vec::new();
        // Section 4.5: one entry, and the last one of the fixed names.
        frame(&mut out, HEADERS, b"\x02\x00\xd9\x80");
        frame(&mut out, DATA, &text(BODY));
        server.end.connection.write(stream, &out);
        server.finish(stream);
        let entries = server.stream(b"\x02\x3f\xe1\x1f");
        let mut last = (Instant::now(), 0);
        while last.0.elapsed() < Duration::from_millis(300) {
            server.end.pump(Duration::from_millis(10)).unwrap();
            let count = server.end.connection.sent();
            if count > last.1 {
                last = (Instant::now(), count);
            }
        }
        say.send(last.1).unwrap();
        server.end.connection.write(entries, b"\x41a\x01b");
        server.linger();
    })
    .unwrap();
    own.ask(GET, false).unwrap();
    let mut reply = Vec::new();
    own.read_to_end(&mut reply).unwrap();
    let head = b"HTTP/3 200 \r\na: b\r\n\r\n";
    assert!(reply == [head, &text(BODY)[..]].concat());
    // The limit of a stream, and what little the others have.
    assert!(sent.recv().unwrap() < (10 << 20) + 100);
}

/// Replies at the same time, of which one makes no sense, and one never
/// comes.
#[test]
fn replies_at_the_same_time() {
    let mut own = meet(|mut server| {
        server.settle(&[]);
        let ids: Vec<u64> = (0..4).map(|_| server.start().unwrap()).collect();
        for &id in ids.iter().rev().take(3) {
            let status = if id == 4 { "20" } else { "200" };
            server.header(id, &[(":status", status)]);
        }
        for part in text(300_000).chunks(7000) {
            server.body(ids[2], part).unwrap();
            server.body(ids[3], &part[1..]).unwrap();
        }
        server.finish(ids[2]);
        server.finish(ids[3]);
        server.linger();
        let connection = &server.end.connection;
        assert_eq!(connection.refused(ids[1]), Some(code::MESSAGE));
        assert_eq!(connection.refused(ids[0]), Some(code::CANCELED));
    })
    .unwrap();
    let mux = &mut own.mux;
    let ids: Vec<u64> = (0..4)
        .map(|_| mux.ask(GET, false, |_| ()).unwrap())
        .collect();
    assert_eq!(ids, [0, 4, 8, 12]);
    let mut texts = [Vec::new(), Vec::new()];
    while !(mux.done(8) && mux.done(12)) {
        mux.turn(Duration::from_millis(1)).unwrap();
        for (id, text) in [8, 12].into_iter().zip(&mut texts) {
            let mut part = Vec::new();
            mux.read(id, &mut part).unwrap();
            text.extend(part);
        }
    }
    assert!(texts[0].ends_with(&text(300_000)));
    assert_eq!(texts[0].len() - texts[1].len(), 43);
    let error = mux.read(4, &mut Vec::new()).unwrap_err();
    let bad = Fault::Protocol(code::MESSAGE, "invalid header");
    assert_eq!(Fault::of(&error), Some(bad));
    assert_eq!(mux.read(0, &mut Vec::new()).unwrap(), Got::Nothing);
    assert_eq!((mux.heard(0), mux.heard(8)), ((false, false), (true, true)));
    mux.leave(0);
    mux.turn(Duration::from_millis(50)).unwrap();
}

/// The end of a connection can come right after the last fields of a reply.
#[test]
fn a_goodbye_after_the_trailer() {
    let (say, over) = channel();
    let mut own = meet(move |mut server| {
        server.settle(&[]);
        let stream = server.start().unwrap();
        server.header(stream, &[(":status", "200")]);
        server.body(stream, b"all").unwrap();
        server.end.pump(Duration::ZERO).unwrap();
        // The end of the stream comes by itself.
        server.header(stream, &[("after", "all")]);
        server.end.pump(Duration::ZERO).unwrap();
        server.finish(stream);
        server.end.pump(Duration::ZERO).unwrap();
        server.end.close(code::NO_ERROR, true);
        say.send(()).unwrap();
    })
    .unwrap();
    own.ask(GET, false).unwrap();
    over.recv().unwrap();
    let mut reply = Vec::new();
    own.read_to_end(&mut reply).unwrap();
    assert_eq!(reply, b"HTTP/3 200 \r\n\r\nall");
    assert_eq!(own.trailer(), b"after: all\r\n");
}

/// A reader can meet a fault of the connection behind bytes that the last turn
/// left alone. The other streams hear of it too.
#[test]
fn a_fault_that_a_reader_meets() {
    let mut own = meet(|mut server| {
        server.settle(&[]);
        let stream = server.start().unwrap();
        server.start().unwrap();
        server.header(stream, &[(":status", "200")]);
        // The stream ends inside of a frame.
        server.end.connection.write(stream, b"\x00\x05par");
        server.finish(stream);
        server.linger();
    })
    .unwrap();
    let mux = &mut own.mux;
    let ids = [0, 1].map(|_| mux.ask(GET, false, |_| ()).unwrap());
    assert_eq!(mux.most(), STREAMS);
    while !mux.ready(ids[0]) {
        mux.turn(Duration::from_millis(1)).unwrap();
    }
    let mut out = Vec::new();
    let error = loop {
        out.clear();
        match mux.read(ids[0], &mut out) {
            Ok(Got::Nothing) => mux.turn(Duration::from_millis(1)).map(drop).unwrap(),
            Ok(_) => {}
            Err(error) => break error,
        }
    };
    let want = Some(Fault::Protocol(code::FRAME, "a frame that is cut off"));
    assert_eq!(Fault::of(&error), want);
    assert!(!mux.lasts() && mux.wake().is_some_and(|time| time <= Instant::now()));
    let error = mux.turn(LONG).unwrap_err();
    assert_eq!(Fault::of(&error), want);
}

#[test]
fn damaged_reply_streams() {
    let fields = |fields: &[(&str, &str)]| {
        let own = |text: &str| text.as_bytes().to_vec();
        let fields: Vec<_> = fields.iter().map(|(n, v)| (own(n), own(v))).collect();
        let mut out = Vec::new();
        frame(&mut out, HEADERS, &qpack::encode(pairs(&fields)));
        out
    };
    let head = fields(&[(":status", "200"), ("content-length", "9"), ("a", "b")]);
    let good = [
        [
            &fields(&[(":status", "103"), ("link", "</a>")])[..],
            &head,
            b"\0\x05hello\x21\x03abc\0\x04 you",
            &fields(&[("x-sum", "1")]),
        ]
        .concat(),
        // This header needs an entry of the table.
        b"\x01\x04\x02\0\xd9\x80\0\x40\x05hello\x40\0\x01a".to_vec(),
    ];
    bu_damage::run("HTTP/3 replies", 8_000, 1 << 18, &good, |bytes| {
        let mut qpack = qpack::Decoder::new(qpack::CAPACITY);
        qpack.instructions(b"\x3f\xbd\x01\x41a\x01b").unwrap();
        let mut stream = Stream::default();
        let (one, two) = bytes.split_at(bytes.len() / 2);
        for (part, after) in [(one, Part::Data), (two, Part::End)] {
            stream.frames.input.room().extend(part);
            if stream.take(0, &mut qpack, Some(after)).is_err() {
                return;
            }
        }
        assert!(stream.over() || stream.frames.waits());
    });
}

#[test]
fn damaged_control_streams() {
    let own = meet(|mut server| server.linger()).unwrap();
    let mut mux = own.mux;
    let mut settings = Vec::new();
    for (id, value) in [(1, 4096), (6, 1 << 20), (7, 100), (0x21, 7)] {
        put(&mut settings, id);
        put(&mut settings, value);
    }
    let mut whole = Vec::new();
    frame(&mut whole, SETTINGS, &settings);
    frame(&mut whole, 0x21, b"unknown");
    frame(&mut whole, GOAWAY, &[8]);
    bu_damage::run("HTTP/3 control", 40_000, 1 << 18, &[whole], |bytes| {
        mux.control.settled = false;
        let mut peer = Peer {
            id: 3,
            kind: Some(CONTROL),
            input: Buffer::default(),
            skip: 0,
        };
        for part in bytes.chunks(9) {
            peer.input.room().extend(part);
            if mux
                .control
                .control(&mut mux.end.connection, &mut peer)
                .is_err()
            {
                return;
            }
        }
    });
}
