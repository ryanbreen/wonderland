//! What a server sends, damaged, to each parser of it.
use crate::{
    auth::{Gate, Login},
    cookies::{Dialect, Jar},
    date,
    url::Url,
    Response,
};
use bu_damage::run;
use std::io;

const REPLIES: &[&[u8]] = &[
    b"HTTP/1.1 200 OK\r\nDate: Thu, 24 Dec 2026 10:20:30 GMT\r\nContent-Length: 11\r\n\
      Content-Disposition: attachment; filename=\"a \\\"b\\\".txt\"\r\nX-Long: one\r\n two\r\n\r\n\
      hello there",
    b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>\r\n\r\nHTTP/1.1 200 OK\r\n\
      Transfer-Encoding: chunked\r\nTrailer: X-Sum\r\n\r\n5;name=\"a;b\"\r\nhello\r\n\
      00c\r\n and goodbye\r\n0\r\nX-Sum: 1\r\n\r\n",
    b"HTTP/1.0 404 Not Found\nConnection: close\n\nnot here",
    b"HTTP/1.1 301 Moved Permanently\r\nLocation: //other.example:8080/a/../b?c#d\r\n\
      Content-Length: 0\r\nConnection: keep-alive\r\n\r\n",
    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
      Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n\x81\x02hi",
];

#[test]
fn damaged_replies() {
    let mut good: Vec<_> = REPLIES.iter().map(|reply| reply.to_vec()).collect();
    let plain = b"plain text, plain text, plain text\n".repeat(4);
    let zip = |format| {
        let mut out = Vec::new();
        bu_flate::encode(&mut &plain[..], &mut out, format, 6, None, 0).unwrap();
        out
    };
    let gzip = zip(bu_flate::Format::Gzip);
    let zlib = zip(bu_flate::Format::Zlib);
    let mut zstd = Vec::new();
    bu_zstd::encode(&plain[..], &mut zstd, 3, true).unwrap();
    for (field, coding, body) in [
        ("Content-Encoding", "gzip", &gzip[..]),
        ("Content-Encoding", "deflate", &zlib),
        ("Content-Encoding", "br", b"\x8f\x00\x80hi\x03"),
        ("Content-Encoding", "zstd", &zstd),
        ("Transfer-Encoding", "gzip, chunked", b"0\r\n\r\n"),
    ] {
        let head = format!("HTTP/1.1 200 OK\r\n{field}: {coding}\r\n\r\n");
        good.push([head.as_bytes(), body].concat());
    }
    run("replies", 100_000, 32 << 20, &good, |bytes| {
        let mut head = Vec::new();
        let mut input = bytes;
        let Ok(reply) = Response::read_switch(&mut input, false, &mut head) else {
            return;
        };
        reply.disposition();
        let _ = reply.copy_decoded(&mut input, io::sink(), true, true);
    });
}

#[test]
fn damaged_addresses() {
    let base = Url::parse(b"https://user:word@www.example.com:8443/one/two?three").unwrap();
    let good = [
        &b"http://www.example.com/a%20b/c?d=e#f"[..],
        b"https://[2001:db8::1]:443/",
        b"//other.example/x",
        b"../../up/./and/../down",
        b"?query",
        b"ftp://u:p@h.example/%2fetc/motd;type=a",
        b"http://0x7f.1/%",
    ]
    .map(<[u8]>::to_vec);
    run("addresses", 50_000, 1 << 16, &good, |bytes| {
        for url in [
            Url::parse(bytes),
            Url::parse_typed(bytes),
            base.resolve(bytes),
        ]
        .into_iter()
        .flatten()
        {
            url.path();
            let _ = url.filename();
            url.folders().for_each(drop);
            base.allows(&url, true);
            assert!(!url.host.iter().any(|b| b"/@\r\n\0".contains(b)));
        }
    });
}

#[test]
fn damaged_cookies() {
    let url = Url::parse(b"https://www.example.com/one/two").unwrap();
    let now = 1_798_110_030;
    let fields = [
        &b"a=b"[..],
        b"SID=31d4d96e407aad42; Path=/; Domain=example.com; Secure; HttpOnly",
        b"lang=en-US; Expires=Fri, 24 Dec 2027 10:20:30 GMT; Path=/one",
        b"c=\"d e\"; Max-Age=3600; SameSite=Lax; domain=.www.example.com",
        b"gone=; expires=Thu, 01-Jan-1970 00:00:01 GMT; max-age=-1",
    ]
    .map(<[u8]>::to_vec);
    run("cookies", 40_000, 1 << 18, &fields, |bytes| {
        let head = [b"HTTP/1.1 200 OK\r\nSet-Cookie: ", bytes, b"\r\n\r\n"].concat();
        let Ok(reply) = Response::read_raw(&mut &head[..], true, &mut Vec::new()) else {
            return;
        };
        for dialect in [Dialect::Curl, Dialect::Wget] {
            let mut jar = Jar::new(dialect);
            jar.store(&url, &reply, now, |_| ());
            let field = jar.field(&url, now).unwrap_or_default();
            assert!(!field.iter().any(u8::is_ascii_control));
            // What is saved comes back as it was.
            let lines = jar.lines(true, now);
            let mut other = Jar::new(dialect);
            other.load(&lines, now);
            assert_eq!(
                other.lines(true, now).escape_ascii().to_string(),
                lines.escape_ascii().to_string()
            );
        }
    });
    let file = [
        b"# Netscape HTTP Cookie File\n\n.example.com\tTRUE\t/\tTRUE\t1829643630\tSID\t31d4\n\
          #HttpOnly_www.example.com\tFALSE\t/one\tFALSE\t0\tlang\ten-US\n\
          www.example.com:81\tFALSE\t/\tFALSE\t0\tempty\t\n"
            .to_vec(),
    ];
    run("cookie files", 40_000, 1 << 18, &file, |bytes| {
        for dialect in [Dialect::Curl, Dialect::Wget] {
            let mut jar = Jar::new(dialect);
            jar.load(bytes, now);
            jar.field(&url, now);
        }
    });
    let dates = [
        &b"Sun, 06 Nov 1994 08:49:37 GMT"[..],
        b"Sunday, 06-Nov-94 08:49:37 GMT",
        b"Sun Nov  6 08:49:37 1994",
        b"Thu, 24 Dec 2026 10:20:30 +0100",
    ]
    .map(<[u8]>::to_vec);
    run("dates", 40_000, 1 << 12, &dates, |bytes| {
        date::parse(bytes).map(date::format);
    });
}

#[test]
fn damaged_challenges() {
    let good = [
        &b"Basic realm=\"a \\\"b\\\" c\""[..],
        b"Digest realm=\"test\", qop=\"auth,auth-int\", nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94\", \
          opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\", algorithm=SHA-256, stale=false",
        b"Negotiate, Digest realm=x, nonce=y, algorithm=MD5-sess, Basic realm=z",
    ]
    .map(<[u8]>::to_vec);
    run("challenges", 40_000, 1 << 17, &good, |bytes| {
        let head = [
            b"HTTP/1.1 407 No\r\nProxy-Authenticate: ",
            bytes,
            b"\r\n\r\n",
        ];
        let Ok(reply) = Response::read_raw(&mut &head.concat()[..], true, &mut Vec::new()) else {
            return;
        };
        let mut gate = Gate::new(Login {
            user: b"me".to_vec(),
            password: b"word".to_vec(),
        });
        if gate.challenge(&reply, true).is_ok() {
            let field = gate.field(b"GET", b"/a", b"").unwrap();
            assert!(!field.iter().any(|b| b.is_ascii_control() && *b != b'\t'));
        }
    });
}
