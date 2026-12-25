//! What a server sends, damaged, to each protocol, and to the parsers that no such transfer gets to.
use super::{
    options, plan,
    services::Services,
    smb::{CLOSE, NEGOTIATE, OPEN, READ, SETUP, TREE, UNTREE},
};
use bu_damage::run;
use bu_http::{auth::base64, url::Url, Response};
use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{self, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const COMMON: &str = "-q -v --stderr /dev/null -i -o /dev/null -m 2 -L --max-redirs 3 -b x=y";

/// Transfers from a server that says the same on each connection, whatever it hears. Each good
/// answer has the exit status that it leads to.
fn transfers(name: &str, options: &str, count: u64, good: &[(u8, &[u8])]) {
    let dir = std::env::temp_dir().join(format!("damaged-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let place = dir.join("s");
    let server = UnixListener::bind(&place).unwrap();
    let answer = Arc::new(Mutex::new(Vec::new()));
    let said = Arc::clone(&answer);
    thread::spawn(move || {
        // The client can leave at any time, and what it says can still be on the way.
        let mut links = VecDeque::new();
        for link in server.incoming().flatten() {
            let bytes: Vec<u8> = said.lock().unwrap().clone();
            let large = bytes.len() > 512;
            let say = move |mut link: UnixStream| {
                let _ = link.write_all(&bytes);
                let _ = link.shutdown(Shutdown::Write);
                link
            };
            // The kernel holds 8 KiB each way. More than that waits for the client, which can
            // wait for its own words to be read, or have gone on to the next connection.
            if large {
                let mut heard = link.try_clone().unwrap();
                thread::spawn(move || io::copy(&mut heard, &mut io::sink()));
                thread::spawn(move || say(link));
                continue;
            }
            links.push_back(say(link));
            links.drain(..links.len().saturating_sub(8));
        }
    });
    let mut args: Vec<OsString> = COMMON.split(' ').map(Into::into).collect();
    args.extend(["--unix-socket".into(), place.into()]);
    args.extend(options.split(' ').map(OsString::from));
    let transfer = |bytes: &[u8]| {
        *answer.lock().unwrap() = bytes.to_vec();
        let operations = options::parse(&args).unwrap_or_else(|_| panic!("options"));
        plan::run(operations)
    };
    for (code, bytes) in good {
        assert_eq!(transfer(bytes), *code, "{name}: {}", bytes.escape_ascii());
    }
    let good: Vec<_> = good.iter().map(|(_, bytes)| bytes.to_vec()).collect();
    run(name, count, 4 << 20, &good, |bytes| {
        let ends = || {
            // An FTP server that says 421 gives status 28 too, but at once.
            let start = Instant::now();
            transfer(bytes) != 28 || start.elapsed() < Duration::from_secs(1)
        };
        // The kernel of a Mac loses the end of one connection in 15,000.
        assert!((0..3).any(|_| ends()), "it waits for more");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn damaged_replies() {
    const ASKED: &[u8] = b"HTTP/1.1 401 Who\r\nWWW-Authenticate: Digest realm=\"a\", nonce=\"b\", \
        qop=\"auth\", algorithm=SHA-256\r\nWWW-Authenticate: Basic realm=\"c\"\r\n\
        Content-Length: 2\r\n\r\nno";
    transfers(
        "http",
        "--compressed -u ann:pw --anyauth http://h.test/a",
        1000,
        &[
            (0, b"HTTP/1.1 200 OK\r\nSet-Cookie: a=b; Path=/; Max-Age=9\r\n\r\nhello"),
            (0, b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\nX: y\r\n\r\n"),
            (0, b"HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.0 200 OK\r\n\r\nto the end"),
            (0, ASKED),
        ],
    );
    transfers(
        "redirects",
        "-e ;auto http://ann:pw@h.test/a/b?c",
        500,
        &[
            (
                47,
                b"HTTP/1.1 302 Found\r\nLocation: ../b/./c?d#e\r\nContent-Length: 0\r\n\r\n",
            ),
            (
                47,
                b"HTTP/1.1 307 Again\r\nLocation: //[::1]:81/b c%zz\xff\r\n\r\n",
            ),
            (
                1,
                b"HTTP/1.1 301 Moved\r\nLocation: file:///etc/hosts\r\n\r\n",
            ),
            (
                47,
                b"HTTP/1.1 303 See\r\nLocation: http://b.test:8080\r\n\r\n",
            ),
        ],
    );
}

#[test]
fn damaged_streams() {
    transfers(
        "ws",
        "ws://h.test/a",
        1000,
        &[(
            0,
            b"HTTP/1.1 101 Go\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n\x01\x02hi\
              \x89\x04ping\x80\x7e\x00\x04 you\x82\x7f\0\0\0\0\0\0\0\x01\0\x88\x05\x03\xe8bye",
        )],
    );
    transfers(
        "mqtt",
        "mqtt://h.test/a/b",
        1000,
        &[(
            0,
            b"\x20\x02\0\0\x90\x03\0\x01\0\x30\x08\0\x03a/bone\xd0\0\x31\x85\0\0\x03a/b\xe0\0",
        )],
    );
    transfers(
        "rtsp",
        "rtsp://h.test/film",
        1000,
        &[
            (0, b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nPublic: DESCRIBE, SETUP\r\nSession: 12;timeout=60\r\n\r\n"),
            (0, b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 4\r\n\r\ndata"),
            (0, b"$\0\0\x04dataRTSP/1.0 404 Not Found\r\nCSeq: 1\r\n\r\n$\x01\0\x02ab"),
        ],
    );
    transfers(
        "telnet",
        "-t TTYPE=vt -t WS=80x24 -t NEW_ENV=A,b -T /dev/null telnet://h.test",
        1000,
        &[(
            0,
            b"\xff\xfd\x18\xff\xfb\x01\xff\xfa\x18\x01\xff\xf0login\r\0\r\n\xff\xff\xff\xfd\x1f\
              \xff\xfd\x27\xff\xfa\x27\x01\xff\xf0\xff\xfc\x01bye\r\n",
        )],
    );
}

#[test]
fn damaged_shares() {
    let reply = |command: u8, words: &[u8], data: &[u8]| {
        let head = [
            &b"\xffSMB"[..],
            &[command, 0, 0, 0, 0, 0x88, 1, 0],
            &[0; 20],
        ]
        .concat();
        let count = (words.len() / 2) as u8;
        let size = (data.len() as u16).to_le_bytes();
        let message = [&head, &[count][..], words, &size, data].concat();
        [&(message.len() as u32).to_be_bytes()[..], &message].concat()
    };
    let mut hello = [0; 34];
    hello[2] = 3;
    hello[7..11].copy_from_slice(&0x4000_u32.to_le_bytes());
    let mut opened = [0; 68];
    opened[55] = 4;
    let mut read = [0; 24];
    (read[10], read[12]) = (4, 60);
    let answer = |opened: &[u8], end: &[u8]| {
        let parts = [
            reply(NEGOTIATE, &hello, b"12345678"),
            reply(SETUP, &[0; 6], b"\0"),
            reply(TREE, &[0; 6], b"A:\0"),
            reply(OPEN, opened, b""),
            reply(READ, &read, b"\0text"),
            end.to_vec(),
            reply(CLOSE, b"", b""),
            reply(UNTREE, b"", b""),
        ];
        parts.concat()
    };
    let whole = answer(&opened, b"");
    opened[55] = 9;
    let short = answer(&opened, &reply(READ, &[0; 24], b""));
    let good = [(0, &whole[..]), (56, &whole[..200]), (18, &short)];
    transfers("smb", "smb://ann:pw@h.test/a/b", 1000, &good);
}

#[test]
fn damaged_media() {
    let message = |kind: u8, body: &[u8]| {
        let head = [
            &b"\x03\0\0\x05\0\0"[..],
            &[body.len() as u8, kind],
            b"\x01\0\0\0",
        ];
        [&head.concat(), body].concat()
    };
    let word = |text: &str| [&[2, 0, text.len() as u8], text.as_bytes()].concat();
    let number = |value: f64| [&[0], &value.to_be_bytes()[..]].concat();
    let status = |code: &str| {
        let code = [b"\x05\x03\0\x04code", &word(code)[..], b"\0\0\x09"].concat();
        message(20, &[word("onStatus"), number(0.0), code].concat())
    };
    let answer = |number: &[u8]| message(20, &[&word("_result")[..], number, b"\x05\x05"].concat());
    let made = [word("_result"), number(2.0), vec![5], number(1.0)].concat();
    let start = [
        [&[3], &[0; 2 * 1536][..]].concat(),
        message(1, b"\0\0\0\x60"),
        answer(&number(1.0)),
        message(20, &made),
        status("NetStream.Play.Start"),
    ]
    .concat();
    let whole = [
        start.clone(),
        message(8, b"\xaf\x01one"),
        message(22, b"\x09\0\0\x02\0\0\x07\0\0\0\0ab\0\0\0\x0d"),
        status("NetStream.Play.Stop"),
    ]
    .concat();
    let refused = [&start[..], &status("NetStream.Play.Failed")].concat();
    let good = [
        (0, &whole[..]),
        (18, &whole[..start.len() + 17]),
        (2, &refused),
        (2, &start),
    ];
    transfers("rtmp", "rtmp://h.test/a/b", 3000, &good);
}

#[test]
fn damaged_mail() {
    let pop = |name: &str, path: &str, answers: &[(u8, &[u8])]| {
        transfers(name, &format!("pop3://ann:pw@h.test/{path}"), 1000, answers);
    };
    pop(
        "pop3",
        "1",
        &[
            (
                0,
                b"+OK <1.2@h>\r\n+OK\r\nUSER\r\nSASL PLAIN\r\n.\r\n+ \r\n+OK\r\n+OK\r\n..a\r\nb\r\n.\r\n",
            ),
            (
                0,
                b"+OK <1.2@h>\r\n-ERR what\r\n+OK\r\n+OK\r\n.\r\n+OK bye\r\n",
            ),
        ],
    );
    transfers(
        "imap",
        "imap://ann:pw@h.test/INBOX;UID=1",
        1000,
        &[(
            0,
            b"* OK hi\r\n* CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR\r\nA001 OK\r\nA002 OK in\r\n\
              * 1 EXISTS\r\n* OK [UIDVALIDITY 7] fine\r\n* LIST () \"/\" {3}\r\na b\r\nA003 OK\r\n\
              * 1 FETCH (UID 1 BODY[] {5}\r\nhello)\r\nA004 OK done\r\n",
        )],
    );
    let nonce = |text: &[u8]| String::from_utf8(base64(text)).unwrap();
    let mut ntlm = b"NTLMSSP\0\x02\0\0\0\x02\0\x02\x000\0\0\0\x05\x82\x89\xa2nonce678".to_vec();
    ntlm.extend(
        b"\0\0\0\0\0\0\0\0\x0c\0\x0c\x002\0\0\0\0\0\0\0\0\0\0\0H\0\x02\0\x02\0H\0\0\0\0\0H\0",
    );
    let digest = b"realm=\"h\",nonce=\"a\\\"b\",qop=\"auth\",algorithm=md5-sess,charset=utf-8";
    let ends = "235 in\r\n250 ok\r\n250 ok\r\n354 go\r\n250 done\r\n221 bye\r\n";
    let session = |way: &str, asks: &[&str]| {
        let asks: String = asks.iter().map(|text| format!("334 {text}\r\n")).collect();
        format!("220 h\r\n250-h\r\n250-SIZE 9\r\n250 AUTH {way}\r\n{asks}{ends}").into_bytes()
    };
    let good = [
        session("PLAIN", &[""]),
        session("LOGIN", &["VXNlcg==", "UGFzcw=="]),
        session("CRAM-MD5", &[&nonce(b"<1.2@h>")]),
        session("DIGEST-MD5", &[&nonce(digest), &nonce(b"rspauth=1")]),
        session("NTLM", &["", &nonce(&ntlm)]),
    ];
    let good: Vec<_> = good.iter().map(|bytes| (0, &bytes[..])).collect();
    let options = "--mail-from a@b.test --mail-rcpt c@d.test -T /dev/null smtp://ann:pw@h.test";
    transfers("smtp", options, 1000, &good);
}

#[test]
fn damaged_directories() {
    transfers(
        "ldap",
        "ldap://h.test/dc=a?cn?sub?(cn=*)",
        1000,
        &[(
            0,
            b"0\x0c\x02\x01\x01a\x07\x0a\x01\0\x04\0\x04\0\
              0\x1d\x02\x01\x02d\x18\x04\x04cn=a0\x100\x0e\x04\x02cn1\x08\x04\x01a\x04\x03\0 b\
              0\x0c\x02\x01\x02e\x07\x0a\x01\0\x04\0\x04\0",
        )],
    );
    transfers(
        "dict",
        "dict://h.test/d:word",
        500,
        &[(0, b"220 h\r\n250 ok\r\n150 1 found\r\n151 \"word\" a \"b\"\r\nit\r\n.\r\n250 ok\r\n221\r\n")],
    );
    transfers(
        "ftp",
        "-I ftp://ann:pw@h.test/d/f",
        1000,
        &[(
            0,
            b"220-h\r\n220 hi\r\n331 pw\r\n230 in\r\n257 \"/a\"\"b\" is\r\n250 d\r\n\
              213 20261224102030\r\n200 I\r\n213 12\r\n350 ok\r\n221 bye\r\n",
        )],
    );
}

#[test]
fn damaged_places() {
    const NOW: i64 = 1_800_000_000;
    let url = Url::parse(b"https://h.test/").unwrap();
    let good = [
        &b"h3=\":443\"; ma=60; persist=1, h2=\"a.test:8443\""[..],
        b"http%2F1.1=\"[::1]:1\"; ma=\"5\"\r\nAge: 40",
        b"new=\"a,b;c\"; x=\"\\\",h2=\", h2=\":1\"; other=1",
        b"clear",
    ];
    let good = good.map(<[u8]>::to_vec);
    run("Alt-Svc", 40_000, 1 << 18, &good, |bytes| {
        let mut text = b"HTTP/1.1 200 OK\r\nAlt-Svc: ".to_vec();
        text.extend(bytes);
        text.extend(b"\r\n\r\n");
        let Ok(reply) = Response::read(&mut &text[..], false, io::sink()) else {
            return;
        };
        let mut services = Services::default();
        services.note(&url, &reply, NOW);
        // The file means the same to who reads it.
        let read = |text: &[u8]| {
            let mut again = Services::default();
            again.load(text);
            again.text(NOW)
        };
        let text = read(&services.text(NOW));
        assert_eq!(read(&text), text);
    });
}

#[test]
fn damaged_addresses() {
    let mut good = b"\0\0\x81\x80\0\x01\0\x02\0\0\0\0\x01h\x04test\0\0\x01\0\x01".to_vec();
    good.extend(b"\xc0\x0c\0\x05\0\x01\0\0\0\x09\0\x04\x01b\xc0\x0e");
    good.extend(b"\xc0\x24\0\x01\0\x01\0\0\0\x09\0\x04\x7f\0\0\x01");
    assert_eq!(
        bu_dns::decode(&good, 0, b"h.test", 1)
            .unwrap()
            .records
            .len(),
        2
    );
    run("DNS answers", 100_000, 1 << 20, &[good], |bytes| {
        let _ = bu_dns::decode(bytes, 0, b"h.test", 1);
    });
}
