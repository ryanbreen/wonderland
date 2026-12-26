use super::{Malformed, Response};

// wget's --post-data and --post-file: the body follows a form
// type and its length, and a GET keeps its fields.
#[test]
fn post_carries_the_body() {
    let mut wire = Vec::new();
    let mut post = super::Request::new(b"POST", b"h:80", b"/notes").unwrap();
    post.set(b"Authorization", b"Basic eA==").unwrap();
    post.send(&mut wire, Some(b"title=\xffbeans")).unwrap();
    assert_eq!(
        wire,
        &b"POST /notes HTTP/1.1\r\nHost: h:80\r\nUser-Agent: Wget\r\nAccept: */*\r\n\
           Accept-Encoding: identity\r\nConnection: Keep-Alive\r\nAuthorization: Basic eA==\r\n\
           Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 12\r\n\r\n\
           title=\xffbeans"[..]
    );
    let mut get = Vec::new();
    let mut request = super::Request::new(b"GET", b"h", b"/").unwrap();
    request.set(b"Range", b"bytes=3-").unwrap();
    request.send(&mut get, None).unwrap();
    assert_eq!(
        get,
        &b"GET / HTTP/1.1\r\nHost: h\r\nUser-Agent: Wget\r\nAccept: */*\r\n\
           Accept-Encoding: identity\r\nConnection: Keep-Alive\r\nRange: bytes=3-\r\n\r\n"[..]
    );
}

#[test]
fn boundaries() {
    let mut wire=b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 200 OK\r\ntRAnsFer-EncoDing: Chunked\r\n\r\n2;foo=bar\r\n\xff\0\r\n0\r\nX-Test: x\r\n\r\nnext".as_slice();
    let head = Response::read(&mut wire, false, io::sink()).unwrap();
    let mut body = Vec::new();
    head.copy_body(&mut wire, &mut body).unwrap();
    assert_eq!(body, b"\xff\0");
    assert_eq!(wire, b"next");
}
use std::io::{self, Read};

#[test]
fn incomplete_or_conflicting_framing() {
    for bytes in [
        b"Content-Length: 3\r\n\r\n12".as_slice(),
        b"Content-Length: 0\r\nContent-Length: 2\r\n\r\n",
        b"Transfer-Encoding: chunked\r\n\r\n2\r\nok\r\n",
    ] {
        let wire = [b"HTTP/1.1 200 OK\r\n".as_slice(), bytes].concat();
        let mut stream = wire.as_slice();
        assert!(Response::read(&mut stream, false, io::sink())
            .and_then(|r| r.copy_body(&mut stream, io::sink()))
            .is_err());
    }
}

/// Small chunks are read together, as far as they lie there whole.
#[test]
fn small_chunks_in_buffers_of_any_size() {
    let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let long = format!("1000\r\n{}\r\n", "z".repeat(4096));
    let start = format!("1\r\na\r\n00A\r\n0123456789\r\n2;x=y\r\nbc\r\n3\nd\r\n\n{long}1\r\ne\r\n");
    let text = format!("a0123456789bcd\r\n{}e", "z".repeat(4096));
    for (end, good) in [
        ("0\r\n\r\nnext", true),
        ("2\r\nfgh\r\n0\r\n\r\n", false),
        ("g\r\n", false),
        ("2\r\nf", false),
    ] {
        let wire = [&head[..], start.as_bytes(), end.as_bytes()].concat();
        for size in (1..90).chain([8192]) {
            let open = || {
                let mut input = io::BufReader::with_capacity(size, &wire[..]);
                let reply = Response::read(&mut input, false, io::sink()).unwrap();
                (reply, input)
            };
            let (reply, mut input) = open();
            let mut out = Vec::new();
            let copied = reply.copy_body(&mut input, &mut out);
            assert!(out.starts_with(text.as_bytes()), "{end:?} {size}");
            assert_eq!(copied.ok(), good.then_some(text.len() as u64));
            let (reply, mut input) = open();
            let (mut body, mut out, mut part) = (reply.body(&mut input), Vec::new(), vec![0; size]);
            let ended = loop {
                match body.read(&mut part) {
                    Ok(0) => break true,
                    Ok(n) => out.extend(&part[..n]),
                    Err(_) => break false,
                }
            };
            assert!(out.starts_with(text.as_bytes()), "{end:?} {size}");
            assert_eq!(ended, good);
        }
    }
}

/// Old servers and small devices send such headers.
#[test]
fn headers_with_other_lines_than_the_standard_has() {
    let read = |text: &str, form| {
        let mut wire = text.as_bytes();
        let reply = match form {
            1 => Response::read(&mut wire, false, io::sink()),
            _ => Response::read_switch(&mut wire, false, &mut Vec::new()),
        }?;
        let x = reply
            .header(b"X")
            .map(|x| String::from_utf8(x.to_vec()).unwrap());
        let (status, mut body) = (reply.status, Vec::new());
        reply.copy_body(&mut wire, &mut body)?;
        Ok((status, x, String::from_utf8(body).unwrap()))
    };
    for form in [1, 2] {
        for (text, status, x) in [
            ("200 OK\nX: a\nContent-Length: 2\n\nok", 200, Some("a")),
            (
                "200 OK\nTransfer-Encoding: chunked\n\n2\nok\n0\n\n",
                200,
                None,
            ),
            (
                "200 OK\r\nX: a\r\n\t b \r\nContent-Length: 2\r\n\r\nok",
                200,
                Some("a b"),
            ),
            // A name with a blank at its end is another name, as in both originals.
            (
                "200 OK\r\nX : c\r\nX: a\rb\r\nY Z: c\r\nContent-Length : 1\r\n\r\nok",
                200,
                Some("a\rb"),
            ),
            ("999 No\r\nContent-Length: 2\r\n\r\nok", 999, None),
        ] {
            let reply: io::Result<_> = read(&format!("HTTP/1.1 {text}"), form);
            let wanted = (status, x.map(str::to_string), "ok".to_string());
            assert_eq!(reply.unwrap(), wanted, "{text}");
        }
        assert!(read("HTTP/1.1 200 OK\r\nX: \0\r\n\r\n", form).is_err());
    }
    // wget takes these too, and curl does not.
    for text in [
        "Broken line\r\nContent-Length: 2",
        "Content-Length: -1",
        "Transfer-Encoding: identity",
    ] {
        let text = format!("HTTP/1.1 200 OK\r\n{text}\r\n\r\nok");
        assert_eq!(read(&text, 1).unwrap().2, "ok");
    }
    let broken = "HTTP/1.1 200 OK\r\nBroken line\r\n\r\n";
    assert!(read(broken, 2).is_err());
    // Whoever shows such a character has to escape it.
    let steers = "HTTP/1.1 200 O\x1b[2K\r\nX: \x1b[2K\r\nContent-Length: 2\r\n\r\nok";
    assert_eq!(read(steers, 1).unwrap().1.as_deref(), Some("\x1b[2K"));
    assert!(read(steers, 2).is_ok());
    // The size of a chunk that comes back in an error has digits alone.
    for (size, shown) in [
        ("FFFFFFFFFFFFFFFF", true),
        ("F\x1b[2J\x1b[H\x1b[8mAAAA", false),
    ] {
        assert_eq!(size.len(), 16);
        let text = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{size}\r\n");
        let error = read(&text, 2).unwrap_err();
        let beyond = matches!(Malformed::of(&error), Some(Malformed::Beyond(_)));
        assert_eq!(beyond, shown, "{size:?}");
    }
}

#[test]
fn replies_of_careless_servers() {
    let read = |fields: &str, body: &str| {
        let wire = format!("HTTP/1.1 200 OK\n{fields}\n{body}");
        let (mut wire, mut raw) = (wire.as_bytes(), Vec::new());
        let reply = Response::read_switch(&mut wire, false, &mut raw)?;
        let (lasts, mut out) = (reply.lasts(), Vec::new());
        reply.copy_body(&mut wire, &mut out)?;
        Ok::<_, io::Error>((String::from_utf8(out).unwrap(), lasts, raw))
    };
    let (body, lasts, raw) = read("X y: 1\n: 2\nContent-Length: 2\n", "ok").unwrap();
    assert_eq!((&body[..], lasts), ("ok", true));
    assert_eq!(raw, b"HTTP/1.1 200 OK\nX y: 1\n: 2\nContent-Length: 2\n\n");
    // Such a name is not the one without the blank, so the end of the connection ends the body.
    assert_eq!(read("Content-Length : 1\n", "all").unwrap().0, "all");
    let both = "Content-Length: 9\nTransfer-Encoding: chunked\n";
    let (body, lasts, _) = read(both, "2\nok\n0\n\n").unwrap();
    assert_eq!((&body[..], lasts), ("ok", false));
    for (fields, want) in [
        ("None\n", Malformed::Colon),
        ("X: \0\n", Malformed::Null),
        ("Content-Length: x\n", Malformed::Length),
        ("Content-Length: 1, 2\n", Malformed::Length),
    ] {
        assert_eq!(Malformed::of(&read(fields, "").unwrap_err()), Some(want));
    }
}

#[test]
fn first_lines_and_large_headers() {
    let read = |head: &str| {
        let wire = format!("{head}\r\nContent-Length: 2\r\n\r\n");
        Response::read_switch(&mut wire.as_bytes(), false, &mut Vec::new())
    };
    for (first, version, status, reason) in [
        ("HTTP/1.1 200OK", "1.1", 200, "OK"),
        ("HTTP/1.1\t200\tOK", "1.1", 200, "OK"),
        ("HTTP/1.0 2000 OK", "1", 200, "0 OK"),
        ("HTTP/2.0 404 No", "1", 404, "No"),
        ("HTTP/2.0", "1", 200, ""),
        ("HTTP/2.0 fine", "1", 200, "fine"),
        ("HTTP/2 404", "1", 404, ""),
        ("http/1.1 503", "1", 503, ""),
    ] {
        let reply = read(first).unwrap();
        assert_eq!((reply.version, reply.status), (version, status), "{first}");
        assert_eq!(reply.reason, reason.as_bytes());
        assert_eq!(reply.lasts(), version == "1.1");
    }
    let row = |size| format!("HTTP/1.1 200 OK\r\nX: {}", "a".repeat(size));
    assert!(read(&row(102_394)).is_ok());
    let rows = |last| {
        let row = format!("X: {}\r\n", "a".repeat(995));
        format!(
            "HTTP/1.1 200 OK\r\n{}X: {}",
            row.repeat(300),
            "a".repeat(last)
        )
    };
    assert!(read(&rows(7157)).is_ok());
    for (head, wrong) in [
        ("HTTP/1.2 200 OK".into(), Malformed::Start),
        ("HTTP/1.1  200 OK".into(), Malformed::Start),
        ("HTTX/1.1 200 OK".into(), Malformed::Start),
        ("HTTP/4 200 OK".into(), Malformed::Version),
        ("HTTP/2 200 OK".into(), Malformed::Later('2')),
        ("HTTP/1.1 099 Low".into(), Malformed::Status),
        ("HTTP/1.1 100x".into(), Malformed::Tail),
        (row(102_395), Malformed::Long),
        (rows(7158), Malformed::Large(307_201)),
    ] {
        let error = read(&head).err().unwrap();
        assert_eq!(Malformed::of(&error), Some(wrong), "{wrong:?}");
    }
}

#[test]
fn requests_reject_added_lines() {
    use super::Request;
    assert!(Request::new(b"GET", b"h", b"/a b").is_err());
    assert!(Request::new(b"GET /x", b"h", b"/").is_err());
    let mut request = Request::new(b"GET", b"h", b"/").unwrap();
    assert!(request.set(b"X", b"1\r\nY: 2").is_err());
    assert!(request.set(b"X: 1\r\nY", b"2").is_err());
}

#[test]
fn a_field_goes_on_in_a_line_that_starts_with_a_blank() {
    let read = |fields: &str| {
        let wire = format!("HTTP/1.1 200 OK\r\n{fields}\r\n");
        Response::read_switch(&mut wire.as_bytes(), false, &mut Vec::new())
    };
    let reply = read("X-Long: one\r\n  two \r\n\tthree\r\nX-B:\r\n b\r\n").unwrap();
    assert_eq!(reply.header(b"x-long").unwrap(), b"one two three");
    assert_eq!(reply.header(b"x-b").unwrap(), b"b");
    assert!(read(" X: 1\r\n").unwrap().header(b"x").is_none());
    // Two readers could disagree about the end of these.
    for fields in [
        "Content-Length: 1\r\n 2\r\n",
        "Transfer-Encoding:\r\n chunked\r\n",
    ] {
        assert!(read(fields).is_err(), "{fields:?}");
    }
}

#[test]
fn content_codings() {
    let mut packed = Vec::new();
    let plain = b"plain text, plain text, plain text\n";
    for (name, format) in [
        ("gzip", bu_flate::Format::Gzip),
        ("deflate", bu_flate::Format::Zlib),
        ("Deflate", bu_flate::Format::Raw),
    ] {
        packed.clear();
        bu_flate::encode(&mut &plain[..], &mut packed, format, 6, None, 0).unwrap();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: {name}\r\nContent-Length: {}\r\n\r\n",
            packed.len()
        );
        let wire = [head.as_bytes(), &packed].concat();
        let decode = |mut wire: &[u8]| {
            let mut out = Vec::new();
            let reply = Response::read(&mut wire, false, io::sink())?;
            let size = reply.copy_decoded(&mut wire, &mut out, true, false);
            size.map(|n| (n, out))
        };
        assert_eq!(
            decode(&wire).unwrap(),
            (packed.len() as u64, plain.to_vec()),
            "{name}"
        );
        assert!(decode(&wire[..wire.len() - 1]).is_err(), "{name}");
    }
}

/// Undo the codings that these fields name, with the output that came before an
/// error.
fn decoded(fields: &str, body: &[u8], transfer: bool) -> (Vec<u8>, Result<u64, String>) {
    let wire = [b"HTTP/1.1 200 OK\r\n", fields.as_bytes(), b"\r\n", body].concat();
    let mut wire = &wire[..];
    let reply = Response::read_switch(&mut wire, false, &mut Vec::new()).unwrap();
    let mut out = Vec::new();
    let size = reply.copy_decoded(&mut wire, &mut out, true, transfer);
    (out, size.map_err(|e| e.to_string()))
}

#[test]
fn chains_of_codings() {
    // Data that no coding makes small, so that every decoder works in many parts.
    let mut state = 1u32;
    let mut plain = Vec::new();
    for _ in 0..100_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        plain.extend((state >> 7).to_le_bytes());
    }
    let zip = |data: &[u8], format| {
        let mut out = Vec::new();
        bu_flate::encode(&mut &data[..], &mut out, format, 1, None, 0).unwrap();
        out
    };
    let once = zip(&plain, bu_flate::Format::Gzip);
    let twice = zip(&once, bu_flate::Format::Zlib);
    let thrice = zip(&twice, bu_flate::Format::Gzip);
    let whole = |fields: &str, body: &[u8], transfer, size: usize| {
        let (out, result) = decoded(fields, body, transfer);
        assert_eq!(result, Ok(size as u64), "{fields}");
        assert!(out == plain, "{fields}");
    };
    whole("Content-Encoding: gzip\r\n", &once, false, once.len());
    let fields = "Content-Encoding: identity, x-gzip,\r\nContent-encoding: Deflate\r\n";
    whole(fields, &twice, false, twice.len());
    let fields = "Content-Encoding: gzip, deflate, gzip\r\n";
    whole(fields, &thrice, false, thrice.len());
    // The size is that of the content, without the transfer codings.
    let fields = "Transfer-Encoding: gzip, deflate, gzip\r\n";
    whole(fields, &thrice, true, plain.len());
    let fields = "Content-Encoding: gzip, deflate\r\nTransfer-Encoding: gzip\r\n";
    whole(fields, &thrice, true, twice.len());
    let mut chunks = format!("{:x}\r\n", twice.len()).into_bytes();
    chunks.extend(&twice);
    chunks.extend(b"\r\n0\r\n\r\n");
    let fields = "Content-Encoding: gzip\r\nTransfer-Encoding: deflate, chunked\r\n";
    whole(fields, &chunks, true, once.len());

    // The first decoder that fails says why, and what came out of the last one
    // before that is written.
    let fails = |body: &[u8], text: &str| {
        let (out, result) = decoded("Content-Encoding: gzip, deflate, gzip\r\n", body, false);
        assert!(
            plain.starts_with(&out) && result.unwrap_err().contains(text),
            "{text}"
        );
        out.len()
    };
    let half = thrice.len() / 2;
    assert!(fails(&thrice[..half], "end too early") > plain.len() / 4);
    let cut = zip(&twice[..half], bu_flate::Format::Gzip);
    assert!(fails(&cut, "end too early") > plain.len() / 4);
    let more = zip(&[&twice[..], b"more"].concat(), bu_flate::Format::Gzip);
    assert_eq!(fails(&more, "Failed writing"), plain.len());
    assert_eq!(fails(&once, "Error while processing"), 0);
}

#[test]
fn codings_that_are_refused() {
    let zstd = b"\x28\xb5\x2f\xfd\x20\x02\x11\x00\x00hi";
    let brotli = b"\x8f\x00\x80hi\x03";
    for (fields, body, transfer, result) in [
        ("Content-Encoding: zstd", &zstd[..], false, Ok(11)),
        ("Content-Encoding: br", brotli, false, Ok(6)),
        (
            "Content-Encoding: none,,br , identity",
            brotli,
            false,
            Ok(6),
        ),
        ("Transfer-Encoding: br", brotli, true, Ok(2)),
        (
            "Transfer-Encoding: br",
            brotli,
            false,
            Err("Unsolicited Transfer-Encoding (br)"),
        ),
        (
            "Transfer-Encoding: chunked, br",
            brotli,
            false,
            Err("(br) was listed after"),
        ),
        (
            "Transfer-Encoding: chunked, br",
            brotli,
            true,
            Err("not being the last"),
        ),
        (
            "Transfer-Encoding: x",
            brotli,
            true,
            Err("Unrecognized content encoding type"),
        ),
        (
            "Content-Encoding: x-br",
            brotli,
            false,
            Err("Unrecognized content encoding type"),
        ),
        (
            "Content-Encoding: br, chunked",
            brotli,
            false,
            Err("Unrecognized content"),
        ),
        ("Content-Encoding: x", b"", false, Ok(0)),
        ("Content-Encoding: br", b"", false, Ok(0)),
        (
            "Content-Encoding: br,none,none,none,none",
            brotli,
            false,
            Err("more than 5"),
        ),
        (
            "Content-Encoding: br",
            &brotli[..4],
            false,
            Err("end too early"),
        ),
        (
            "Content-Encoding: br",
            b"\x8f\x00\x80hi\x03+",
            false,
            Err("Failed writing"),
        ),
        (
            "Content-Encoding: br",
            b"\x11",
            false,
            Err("Unrecognized or bad HTTP"),
        ),
        (
            "Content-Encoding: zstd",
            &zstd[..10],
            false,
            Err("end too early"),
        ),
        (
            "Content-Encoding: zstd",
            b"junk",
            false,
            Err("Unrecognized or bad HTTP"),
        ),
        (
            "Content-Encoding: gzip",
            b"a plain page",
            false,
            Err("incorrect header check"),
        ),
        // The connection ends before the body.
        (
            "Content-Encoding: br\r\nContent-Length: 6",
            &brotli[..4],
            false,
            Err("end of file"),
        ),
        (
            "Content-Encoding: zstd\r\nContent-Length: 11",
            &zstd[..5],
            false,
            Err("end of file"),
        ),
    ] {
        let (_, got) = decoded(&format!("{fields}\r\n"), body, transfer);
        match result {
            Ok(size) => assert_eq!(got, Ok(size), "{fields}"),
            Err(text) => assert!(
                got.as_ref().is_err_and(|e| e.contains(text)),
                "{fields} {got:?}"
            ),
        }
    }
    // Only a request that can ask for transfer codings has them in its reply.
    let text = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n";
    assert!(Response::read_raw(&mut &text[..], false, &mut Vec::new()).is_err());
}

#[test]
fn disposition_names_one_file() {
    for (field, name) in [
        ("attachment; filename=\"a b.txt\"", Some("a b.txt")),
        (
            "attachment; name=\"x;filename=y\"; FileName=c.txt ; z=1",
            Some("c.txt"),
        ),
        ("inline; filename=\"../../etc/passwd\"", Some("passwd")),
        ("attachment; filename=\"C:\\dir\\q\\\"t\"", Some("q\"t")),
        ("filename=x; attachment", Some("x")),
        ("attachment; filename=\"..\"", None),
        ("attachment; filename=\"open", None),
        ("attachment", None),
    ] {
        let wire = format!("HTTP/1.1 200 OK\r\nContent-Disposition: {field}\r\n\r\n");
        let reply = Response::read(&mut wire.as_bytes(), false, io::sink()).unwrap();
        assert_eq!(
            reply.disposition().as_deref(),
            name.map(str::as_bytes),
            "{field}"
        );
    }
}

#[test]
fn connections_that_last() {
    for (head, lasts) in [
        ("HTTP/1.1 200 OK\r\nContent-Length: 0", true),
        ("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked", true),
        ("HTTP/1.1 304 Not Modified", true),
        ("HTTP/1.1 200 OK", false),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: x, Close",
            false,
        ),
        ("HTTP/1.0 200 OK\r\nContent-Length: 0", false),
        (
            "HTTP/1.0 200 OK\r\nContent-Length: 0\r\nConnection: Keep-Alive",
            true,
        ),
    ] {
        let text = [head, "\r\n\r\n"].concat();
        let reply = Response::read_raw(&mut text.as_bytes(), false, &mut Vec::new());
        assert_eq!(reply.unwrap().lasts(), lasts, "{head}");
    }
    let text = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: h2c\r\n\r\nnext";
    assert!(Response::read_raw(&mut &text[..], false, &mut Vec::new()).is_err());
    let mut input = &text[..];
    let reply = Response::read_switch(&mut input, false, &mut Vec::new()).unwrap();
    assert_eq!((reply.status, input), (101, &b"next"[..]));
    // A length means nothing there, as what follows is no HTTP.
    let mut input = &b"HTTP/1.1 101 Switching Protocols\r\nContent-Length: 2\r\n\r\nnext"[..];
    let reply = Response::read_switch(&mut input, false, &mut Vec::new()).unwrap();
    let mut out = Vec::new();
    reply.copy_body(&mut input, &mut out).unwrap();
    assert_eq!(out, b"next");
    // The rest of a folded value is no field of its own.
    for (count, fits) in [(5000, true), (5001, false)] {
        let text = [
            "HTTP/1.1 200 OK\r\n",
            &"a: b\r\n".repeat(count),
            " c\r\n\r\n",
        ]
        .concat();
        let reply = Response::read_switch(&mut text.as_bytes(), false, &mut Vec::new());
        assert_eq!(reply.is_ok(), fits, "{count}");
    }
}

#[test]
fn zones_stay_here() {
    use super::url::Url;
    for (text, host, authority) in [
        ("http://[FE80::1%25en0]:81/", "fe80::1%en0", "[fe80::1]:81"),
        ("http://[fe80::1%eth0]/", "fe80::1%eth0", "[fe80::1]"),
        ("http://[::1]/", "::1", "[::1]"),
    ] {
        let url = Url::parse(text.as_bytes()).unwrap();
        assert_eq!(url.host, host.as_bytes());
        assert_eq!(url.authority, authority.as_bytes());
    }
    assert!(Url::parse(b"http://[fe80::1%25a/b]/").is_err());
    assert!(Url::parse(b"http://fe80%25en0/").is_err());
}
