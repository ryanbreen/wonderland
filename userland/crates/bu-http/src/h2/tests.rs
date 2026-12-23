use super::*;
use crate::Response;

/// A server that has its frames ready.
struct Script(io::Cursor<Vec<u8>>, Vec<u8>);
impl Read for Script {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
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
    let script = Script(io::Cursor::new(replies), Vec::new());
    let mut exchange = Exchange::new(script);
    exchange.ask(ASK, true, false)?;
    let mut input = BufReader::new(exchange);
    let (mut head, mut body) = (Vec::new(), Vec::new());
    Response::read_two(&mut input, false, &mut head)?.copy_body(&mut input, &mut body)?;
    let sent = std::mem::take(&mut input.get_mut().io.get_mut().1);
    Ok((String::from_utf8(head).unwrap(), body, sent))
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
        "HTTP/2 103 \r\nlink: </s>\r\n\r\nHTTP/2 200 \r\ncontent-length: 4\r\nx-a: b\r\n\r\n"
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
    assert_eq!(fault(server(&refused)), Fault::Stream(1, 11));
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
    let script = Script(io::Cursor::new(script), Vec::new());
    let mut exchange = Exchange::new(script);
    exchange.ask(ASK, false, true).unwrap();
    exchange.write_all(&body).unwrap();
    exchange.finish().unwrap();
    let mut head = Vec::new();
    let reply = Response::read_two(&mut BufReader::new(&mut exchange), false, &mut head).unwrap();
    assert_eq!((reply.status, reply.version), (204, "2"));
    let sent = &exchange.io.get_ref().1;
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
    let script = Script(io::Cursor::new(script), Vec::new());
    let mut input = BufReader::new(Exchange::new(script));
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
