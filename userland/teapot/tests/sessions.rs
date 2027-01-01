//! Clients of a stream block and of a mail block, and the servers that get them.
use bu_tls::{Client, Identity, Settings, Trust};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream, UdpSocket},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const WAIT: Option<Duration> = Some(Duration::from_secs(10));
const PEM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../crates/bu-tls/tests/data/asked.pem"
);

struct Server(Child, PathBuf);
impl Server {
    fn new(name: &str, blocks: &str, port: u16) -> Self {
        let folder = std::env::temp_dir().join(format!("teapot-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let text =
            format!("daemon off; pid pid; error_log error.log info; events {{}}\n{blocks}\n");
        fs::write(folder.join("nginx.conf"), text).unwrap();
        let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-p")
            .arg(&folder)
            .args(["-c", "nginx.conf"])
            .stdin(Stdio::null())
            .spawn();
        let begun = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(begun.elapsed() < Duration::from_secs(20), "the start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(server.unwrap(), folder)
    }
    fn log(&self) -> String {
        fs::read_to_string(self.1.join("error.log")).unwrap()
    }
    fn signal(&self, name: &str) {
        let kill = Command::new("kill")
            .args([&format!("-{name}"), &self.0.id().to_string()])
            .status();
        assert!(kill.unwrap().success());
    }
    /// Have it end once its clients are gone, which they are.
    fn quit(&mut self) {
        self.signal("QUIT");
        let begun = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            assert!(begun.elapsed() < Duration::from_secs(10), "the end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = Command::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
        let _ = fs::remove_dir_all(&self.1);
    }
}
/// A server of our own, which has each client in a thread.
fn serve(talk: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let talk = Arc::new(talk);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let talk = Arc::clone(&talk);
            std::thread::spawn(move || talk(stream.unwrap()));
        }
    });
    port
}
fn port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}
fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(WAIT).unwrap();
    stream
}
/// The next line, without its end. The end of the connection is an empty one.
fn line(stream: &mut impl Read) -> String {
    let mut line = Vec::new();
    let mut byte = [0];
    while stream.read(&mut byte).unwrap_or(0) == 1 && byte[0] != b'\n' {
        line.push(byte[0]);
    }
    String::from_utf8(line).unwrap().trim_end().into()
}

/// A first message of TLS that asks for a server, with so many bytes that mean nothing: RFC 8446
/// section 4.1.2, RFC 6066 section 3 for the name, and RFC 7685 for the rest.
fn hello(name: &str, more: usize) -> Vec<u8> {
    let size = |size: usize| (size as u16).to_be_bytes();
    let name = name.as_bytes();
    let mut own = [&[0, 0], &size(name.len() + 5)[..], &size(name.len() + 3)].concat();
    own.extend([&[0], &size(name.len())[..], name].concat());
    if more > 0 {
        own.extend([&[0, 21], &size(more)[..], &vec![0; more]].concat());
    }
    let ahead = [&[3, 3][..], &[7; 32], b"\0\0\x02\x13\x01\x01\0"].concat();
    let whole = [&ahead, &size(own.len())[..], &own].concat();
    let long = (whole.len() as u32).to_be_bytes();
    let whole = [&[1], &long[1..], &whole].concat();
    let records = whole.chunks(16384);
    let records = records.map(|part| [&[22, 3, 1], &size(part.len())[..], part].concat());
    records.collect::<Vec<_>>().concat()
}

/// A server gets all of a client that said first whom it wants, and the end of it, while the
/// client still waits for the answer.
#[test]
fn a_stream_is_whole_both_ways() {
    let echo = |own: &'static [u8]| {
        serve(move |mut stream| {
            stream.write_all(own).unwrap();
            let mut all = Vec::new();
            stream.read_to_end(&mut all).unwrap();
            stream.write_all(&all).unwrap();
        })
    };
    let (own, one, other) = (port(), echo(b"1"), echo(b"2"));
    let blocks = format!(
        "stream {{ map $ssl_preread_server_name $to {{ one.test 127.0.0.1:{one};
        default 127.0.0.1:{other}; }}
        server {{ listen 127.0.0.1:{own}; ssl_preread on; proxy_pass $to; proxy_half_close on;
        proxy_buffer_size 1k; }} }}"
    );
    let _server = Server::new("stream", &blocks, own);
    let hello = hello("one.test", 0);
    let text: Vec<u8> = (0..3_000_000u32)
        .map(|number| (number % 251) as u8)
        .collect();
    for (first, wanted) in [(&hello[..], b'1'), (b"GET / HTTP/1.0\r\n\r\n", b'2')] {
        let mut stream = connect(own);
        let mut reader = stream.try_clone().unwrap();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            reader.read_to_end(&mut all).unwrap();
            all
        });
        // In two pieces, and then all the rest.
        stream.write_all(&first[..7]).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        stream.write_all(&first[7..]).unwrap();
        stream.write_all(&text).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let answer = reader.join().unwrap();
        assert_eq!(answer[0], wanted);
        assert!(answer[1..] == [first, &text].concat(), "{}", answer.len());
    }
}

/// A user goes to the server that another one names, with a password that cannot be a command.
/// What comes behind STARTTLS without TLS is no command either.
#[test]
fn a_mail_server_gets_the_user_and_nothing_else() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let own_heard = Arc::clone(&heard);
    let mailer = serve(move |mut stream| {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        stream.write_all(b"* OK hello\r\n").unwrap();
        let mut waits = 3;
        for text in reader.by_ref().lines() {
            let text = text.unwrap();
            own_heard.lock().unwrap().push(text.clone());
            waits -= 1;
            let answer = match waits {
                1.. => "+ go on".into(),
                0 => "a OK in".into(),
                _ => format!("* heard {text}"),
            };
            stream.write_all((answer + "\r\n").as_bytes()).unwrap();
        }
    });
    let asked = Arc::new(Mutex::new(0));
    let own_asked = Arc::clone(&asked);
    let authority = serve(move |mut stream| {
        let mut user = String::new();
        loop {
            let line = line(&mut stream);
            if let Some(name) = line.strip_prefix("Auth-User: ") {
                user = name.into();
            }
            if line.is_empty() {
                break;
            }
        }
        *own_asked.lock().unwrap() += 1;
        let status = match user.as_str() {
            "good" => format!("OK\r\nAuth-Server: 127.0.0.1\r\nAuth-Port: {mailer}"),
            _ => "Who are you?\r\nAuth-Wait: 1".into(),
        };
        let head = format!("HTTP/1.0 200 OK\r\nAuth-Status: {status}\r\n\r\n");
        stream.write_all(head.as_bytes()).unwrap();
    });
    let (own, strict) = (port(), port());
    let blocks = format!(
        "mail {{ server_name mx.test; auth_http 127.0.0.1:{authority}/auth; proxy_pass_error_message on;
        ssl_certificate {PEM}; ssl_certificate_key {PEM}; starttls on;
        server {{ listen 127.0.0.1:{own}; protocol imap; }}
        server {{ listen 127.0.0.1:{strict}; protocol imap; imap_auth cram-md5; }} }}"
    );
    let server = Server::new("mail", &blocks, own);

    let mut stream = connect(own);
    assert_eq!(line(&mut stream), "* OK IMAP4 ready");
    let mut say = |text: &str| {
        stream.write_all(text.as_bytes()).unwrap();
        line(&mut stream)
    };
    assert_eq!(say("a LOGIN bad x\r\n"), "a NO Who are you?");
    // \0good\0x\r\nb DELETE INBOX
    let plain = "AGdvb2QAeA0KYiBERUxFVEUgSU5CT1g=";
    let refused = "a BAD invalid command";
    assert_eq!(say(&format!("a AUTHENTICATE PLAIN {plain}\r\n")), refused);
    assert_eq!(*asked.lock().unwrap(), 1);
    assert!(heard.lock().unwrap().is_empty());
    // The next command can be there before the server is.
    assert_eq!(say("a LOGIN \"good\" {3+}\r\np w\r\nb NOOP\r\n"), "a OK in");
    assert_eq!(line(&mut stream), "* heard b NOOP");
    let all = ["a LOGIN {4}", "good {3}", "p w", "b NOOP"];
    assert_eq!(*heard.lock().unwrap(), all);

    // No way in but those that the configuration names.
    for words in [
        "LOGIN good w",
        "AUTHENTICATE LOGIN",
        "AUTHENTICATE PLAIN AGdvb2QAdw==",
    ] {
        let mut stream = connect(strict);
        assert_eq!(line(&mut stream), "* OK IMAP4 ready");
        stream
            .write_all(format!("a {words}\r\n").as_bytes())
            .unwrap();
        assert_eq!(line(&mut stream), refused, "{words}");
    }
    assert_eq!(*asked.lock().unwrap(), 2);

    let mut stream = connect(own);
    assert_eq!(line(&mut stream), "* OK IMAP4 ready");
    stream.write_all(b"a STARTTLS\r\nb LOGOUT\r\n").unwrap();
    assert_eq!(line(&mut stream), "a OK completed");
    let settings = Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(stream, b"mx.test", &settings).unwrap();
    client.write_all(b"c NOOP\r\n").unwrap();
    client.flush().unwrap();
    assert_eq!(line(&mut client), "c OK completed");
    let log = server.log();
    assert!(!log.contains("p w") && !log.contains("DELETE"), "{log}");
}

/// Whoever names a server has to pass the rules of that one, before TLS and in it. A name does not
/// lead around them, nor does it lead around those of the server for all other names.
#[test]
fn a_client_passes_the_rules_of_the_server_that_it_names() {
    let (told, own, open) = (port(), port(), port());
    let server = |port: &str, name: &str, rest: &str| {
        format!("server {{ listen 127.0.0.1:{port}; server_name {name}; {rest} }}\n")
    };
    let mut blocks = format!(
        "stream {{ limit_conn_zone $binary_remote_addr zone=own:64k;
        ssl_certificate {PEM}; ssl_certificate_key {PEM};
        server {{ listen 127.0.0.1:{open}; return open; }}"
    );
    let to = serve(|mut stream| {
        let _ = stream.write_all(b"in\n");
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let ways = [
        (told.to_string(), "ssl_preread on;"),
        (format!("{own} ssl"), ""),
    ];
    for (port, way) in ways {
        let to = format!("{way} proxy_pass 127.0.0.1:{to};");
        let trusts = "set_real_ip_from 127.0.0.1;";
        blocks += &server(&port, "all.test", &to);
        blocks += &server(&port, "no.test", &format!("{to} deny 127.0.0.1;"));
        blocks += &server(&port, "one.test", &format!("{to} limit_conn own 1;"));
        blocks += &server(&port, "far.test", &format!("{to} {trusts} deny 127.0.0.1;"));
    }
    let _server = Server::new("rules", &(blocks + "}"), open);
    let enter = |port, name: &str| -> (String, Box<dyn Read>) {
        let mut stream = connect(port);
        if port == told {
            stream.write_all(&hello(name, 0)).unwrap();
            return (line(&mut stream), Box::new(stream));
        }
        let settings = Settings {
            trust: Trust::Anyone,
            ..Settings::default()
        };
        match Client::connect(stream, name.as_bytes(), &settings) {
            Ok(mut client) => (line(&mut client), Box::new(client)),
            Err(_) => (String::new(), Box::new(std::io::empty())),
        }
    };
    for port in [told, own] {
        assert_eq!(enter(port, "all.test").0, "in");
        assert_eq!(enter(port, "no.test").0, "");
        // Without a header of the PROXY protocol there is no other address to trust.
        assert_eq!(enter(port, "far.test").0, "");
        for _ in 0..2 {
            // The one before it can be on its way out.
            let begun = Instant::now();
            let _first = loop {
                let (first, stream) = enter(port, "one.test");
                if first == "in" {
                    break stream;
                }
                assert!(begun.elapsed() < Duration::from_secs(10), "the place");
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(enter(port, "one.test").0, "");
        }
    }
}

/// The header of the PROXY protocol goes ahead of what the client said already.
#[test]
fn a_server_hears_first_whose_connection_it_is() {
    let to = serve(|mut stream| {
        let first = line(&mut stream);
        let mut rest = [0; 5];
        stream.read_exact(&mut rest).unwrap();
        let rest = String::from_utf8_lossy(&rest[..])
            .escape_debug()
            .to_string();
        let first = first.starts_with("PROXY TCP4 127.0.0.1 127.0.0.1 ");
        stream
            .write_all(format!("{first} {rest}\n").as_bytes())
            .unwrap();
    });
    let (told, own, open) = (port(), port(), port());
    let blocks = format!(
        "stream {{ proxy_protocol on; ssl_certificate {PEM}; ssl_certificate_key {PEM};
        server {{ listen 127.0.0.1:{open}; return open; }}
        server {{ listen 127.0.0.1:{told}; ssl_preread on; proxy_pass 127.0.0.1:{to}; }}
        server {{ listen 127.0.0.1:{own} ssl; proxy_pass 127.0.0.1:{to}; }} }}"
    );
    let _server = Server::new("whose", &blocks, open);
    let mut stream = connect(told);
    let first = hello("one.test", 0);
    stream.write_all(&first).unwrap();
    let shown = String::from_utf8_lossy(&first[..5]);
    assert_eq!(
        line(&mut stream),
        format!("true {}", shown.escape_debug()).trim_end()
    );
    let settings = Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(connect(own), b"one.test", &settings).unwrap();
    client.write_all(b"HELLO").unwrap();
    client.flush().unwrap();
    assert_eq!(line(&mut client), "true HELLO");
}

/// What one listener read goes to another in parts, however much that is, and no client ends the
/// worker of the others.
#[test]
fn a_long_first_message_is_passed_on() {
    let echo = serve(|mut stream| {
        let mut other = stream.try_clone().unwrap();
        let _ = std::io::copy(&mut stream, &mut other);
    });
    let (own, tls, open) = (port(), port(), port());
    let blocks = format!(
        "worker_processes 1;
        stream {{ ssl_certificate {PEM}; ssl_certificate_key {PEM}; preread_buffer_size 200k;
        server {{ listen 127.0.0.1:{open}; proxy_pass 127.0.0.1:{echo}; }}
        server {{ listen 127.0.0.1:{own}; ssl_preread on; pass 127.0.0.1:{tls}; }}
        server {{ listen 127.0.0.1:{tls} ssl; return in; }} }}"
    );
    let server = Server::new("long", &blocks, open);
    let mut other = connect(open);
    let settings = Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(connect(own), b"one.test", &settings).unwrap();
    assert_eq!(line(&mut client), "in");
    for more in [20_000, 40_000, 65_000] {
        let mut stream = connect(own);
        let _ = stream.write_all(&hello("one.test", more));
        // The answer of the handshake, or the refusal.
        assert_eq!(
            stream.read(&mut [0]).unwrap(),
            1,
            "{more}: {}",
            server.log()
        );
    }
    other.write_all(b"still here\n").unwrap();
    assert_eq!(line(&mut other), "still here");
}

/// A client that says whom it wants while the configuration changes goes to the listener that has
/// the address then, also where one process does it all.
#[test]
fn a_client_is_passed_on_across_a_reload() {
    let (own, next, open) = (port(), port(), port());
    let blocks = |text: &str, more: &str| {
        format!(
            "master_process off;
            stream {{ {more} server {{ listen 127.0.0.1:{own}; ssl_preread on; pass 127.0.0.1:{next}; }}
            server {{ listen 127.0.0.1:{next}; return {text}; }}
            server {{ listen 127.0.0.1:{open}; return {text}; }} }}"
        )
    };
    let server = Server::new("across", &blocks("old", ""), open);
    let mut stream = connect(own);
    let first = hello("one.test", 0);
    stream.write_all(&first[..9]).unwrap();
    // The worker has to know it before the signal comes.
    std::thread::sleep(Duration::from_millis(200));
    let more = format!("server {{ listen 127.0.0.1:{}; return x; }}", port());
    let text = format!(
        "daemon off; pid pid; error_log error.log info; events {{}}\n{}\n",
        blocks("new", &more)
    );
    fs::write(server.1.join("nginx.conf"), text).unwrap();
    let pid = server.0.id().to_string();
    assert!(Command::new("kill")
        .args(["-HUP", &pid])
        .status()
        .unwrap()
        .success());
    let begun = Instant::now();
    while line(&mut connect(open)) != "new" {
        assert!(begun.elapsed() < Duration::from_secs(20), "the reload");
        std::thread::sleep(Duration::from_millis(20));
    }
    stream.write_all(&first[9..]).unwrap();
    assert_eq!(line(&mut stream), "new", "{}", server.log());
}

const INPUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");

/// However a client comes to a listener, all rules of that one hold. What a client showed to the
/// listener that passed it on counts there only if its own authorities vouch for it.
#[test]
fn a_client_that_is_passed_on_passes_the_rules_there() {
    let [asks, silent, open] = [port(), port(), port()];
    let authority = format!("{INPUT}/authority.pem");
    let other = format!("{INPUT}/two.pem");
    let wants = |own: &str| format!("ssl_verify_client on; ssl_client_certificate {own};");
    let tls = format!("ssl_certificate {PEM}; ssl_certificate_key {PEM};");
    let mut to = String::new();
    let mut place = |name: &str| {
        let port = port();
        to += &format!("{name}.test 127.0.0.1:{port};");
        format!("listen 127.0.0.1:{port}")
    };
    let told = "return \"$ssl_client_verify\\n\";";
    let streams = [
        format!("{} ssl; {} {told}", place("same"), wants(&authority)),
        format!("{} ssl; {} {told}", place("other"), wants(&other)),
        // It has no authorities to go by.
        format!("{}; {} {told}", place("plain"), wants(&authority)),
        format!("{} ssl; deny all; {told}", place("shut")),
        format!("{} ssl; ssl_reject_handshake on; {told}", place("rejects")),
    ];
    let web = [
        format!("{} ssl; {}", place("web-same"), wants(&authority)),
        format!("{} ssl; {}", place("web-other"), wants(&other)),
    ];
    let mail = [
        format!("{} ssl; {}", place("mail-same"), wants(&authority)),
        format!("{} ssl; {}", place("mail-other"), wants(&other)),
    ];
    let servers = |all: &[String], more: &str| -> String {
        let all = all.iter().map(|own| format!("server {{ {own} {more} }}\n"));
        all.collect()
    };
    let blocks = format!(
        "stream {{ {tls} map $ssl_server_name $to {{ {to} }}
        server {{ listen 127.0.0.1:{open}; return open; }}
        server {{ listen 127.0.0.1:{asks} ssl; ssl_verify_client optional_no_ca; pass $to; }}
        server {{ listen 127.0.0.1:{silent} ssl; pass $to; }}\n{} }}
        http {{ access_log off; {tls} {} }}
        mail {{ {tls} auth_http 127.0.0.1:{open}; {} }}",
        servers(&streams, ""),
        servers(&web, "location / { return 200 $ssl_client_verify; }"),
        servers(&mail, "protocol imap;")
    );
    let _server = Server::new("passed", &blocks, open);
    let [certificate, key] = ["pem", "key"].map(|end| fs::read(format!("{INPUT}/anna.{end}")));
    let anna = Identity::read(&certificate.unwrap(), &key.unwrap()).unwrap();
    let enter = |port, name: &str, identity| {
        let settings = Settings {
            trust: Trust::Anyone,
            identity,
            ..Settings::default()
        };
        let name = format!("{name}.test");
        let mut client = Client::connect(connect(port), name.as_bytes(), &settings).unwrap();
        if name.starts_with("web") {
            let request = format!("GET / HTTP/1.0\r\nHost: {name}\r\n\r\n");
            client.write_all(request.as_bytes()).unwrap();
            client.flush().unwrap();
        }
        line(&mut client)
    };
    let good = [
        ("same", "SUCCESS"),
        ("web-same", "HTTP/1.1 200 OK"),
        ("mail-same", "* OK IMAP4 ready"),
    ];
    let bad = "HTTP/1.1 400 Bad Request";
    let others = [
        ("other", ""),
        ("plain", ""),
        ("shut", ""),
        ("rejects", ""),
        ("web-other", bad),
        ("mail-other", "* BYE SSL certificate error"),
    ];
    for (name, wanted) in good.iter().chain(&others) {
        assert_eq!(enter(asks, name, Some(&anna)), *wanted, "{name}");
    }
    // Whoever showed none has none, whether it was asked or not.
    for (port, identity) in [(asks, None), (silent, Some(&anna))] {
        for (name, wanted) in [
            ("same", ""),
            ("web-same", bad),
            ("mail-same", "* BYE No required SSL certificate"),
        ] {
            assert_eq!(enter(port, name, identity), wanted, "{name}");
        }
    }
}

/// A client that goes away while the name of its server has no address yet is let go, also where
/// that wait has no end. One that said something and then no more is a client whose words still go
/// to the server.
#[test]
fn a_client_that_leaves_ahead_of_an_address_is_let_go() {
    let names = UdpSocket::bind("127.0.0.1:0").unwrap();
    let resolver = names.local_addr().unwrap();
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let to = serve(move |mut stream| {
        tell.lock().unwrap().send(line(&mut stream)).unwrap();
    });
    let [own, hears, mail, open] = [port(), port(), port(), port()];
    let blocks = format!(
        "stream {{ resolver {resolver} ipv6=off; resolver_timeout 0; map 1 $to {{ default a.test:{to}; }}
        server {{ listen 127.0.0.1:{open}; return open; }}
        server {{ listen 127.0.0.1:{own}; proxy_pass $to; }}
        server {{ listen 127.0.0.1:{hears}; ssl_preread on; proxy_pass $to; }} }}
        mail {{ resolver {resolver}; resolver_timeout 0; auth_http 127.0.0.1:{open};
        server {{ listen 127.0.0.1:{mail}; protocol smtp; }} }}"
    );
    let mut server = Server::new("leaves", &blocks, open);
    let mut stays = connect(own);
    stays.write_all(b"words\n").unwrap();
    stays.shutdown(Shutdown::Write).unwrap();
    for (port, first) in [(own, &b""[..]), (hears, &hello("one.test", 0)), (mail, b"")] {
        let mut stream = connect(port);
        stream.write_all(first).unwrap();
        // It is there, and in the middle of the wait.
        std::thread::sleep(Duration::from_millis(100));
        stream.shutdown(Shutdown::Write).unwrap();
        assert_eq!(stream.read(&mut [0]).unwrap(), 0, "{port}");
    }

    // The question about the first name gets its answer now: RFC 1035 section 4.
    let mut room = [0; 512];
    names.set_read_timeout(WAIT).unwrap();
    let (question, from) = loop {
        let (count, from) = names.recv_from(&mut room).unwrap();
        let own = &room[..count];
        if own[12..].starts_with(b"\x01a\x04test\0") {
            break (own[12..12 + 8 + 4].to_vec(), from);
        }
    };
    let head = [&room[..2], b"\x81\x80\0\x01\0\x01\0\0\0\0"].concat();
    let own = b"\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04\x7f\0\0\x01";
    let answer = [&head, &question, &own[..]].concat();
    names.send_to(&answer, from).unwrap();
    assert_eq!(told.recv_timeout(WAIT.unwrap()).unwrap(), "words");
    drop(stays);
    server.quit();
}

/// A server that ends in the middle of what the client says may have said something before that.
#[test]
fn an_answer_reaches_a_client_that_still_sends() {
    // The first window of a connection has room for it, so all of it is here when the server ends.
    const SIZE: usize = 50_000;
    let to = serve(|mut stream| {
        stream.read_exact(&mut [0]).unwrap();
        stream.write_all(&[7; SIZE]).unwrap();
        // The rest of the client is here and nobody reads it, so the connection breaks.
        std::thread::sleep(Duration::from_millis(200));
    });
    let own = port();
    let blocks = format!(
        "stream {{ server {{ listen 127.0.0.1:{own}; proxy_pass 127.0.0.1:{to};
        proxy_download_rate 40k; }} }}"
    );
    let server = Server::new("answer", &blocks, own);
    let mut stream = connect(own);
    let mut sender = stream.try_clone().unwrap();
    let sender = std::thread::spawn(move || {
        for _ in 0..20 {
            if sender.write_all(&[1; 1000]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    });
    let mut all = Vec::new();
    let _ = stream.read_to_end(&mut all);
    sender.join().unwrap();
    assert_eq!(all.len(), SIZE, "{}", server.log());
}

/// A worker that ends tells a client of HTTP so, also one that another listener passes on only
/// then.
#[test]
fn a_client_that_is_passed_on_at_the_end_leaves_too() {
    let [own, web] = [port(), port()];
    let blocks = format!(
        "stream {{ server {{ listen 127.0.0.1:{own} proxy_protocol; pass 127.0.0.1:{web}; }} }}
        http {{ access_log off; keepalive_timeout 1h; server {{ listen 127.0.0.1:{web};
        location / {{ return 200 in; }} }} }}"
    );
    let mut server = Server::new("end", &blocks, web);
    let mut stream = connect(own);
    stream.write_all(b"PROXY TCP4 127.0.0.1 ").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    server.signal("QUIT");
    while TcpStream::connect(("127.0.0.1", web)).is_ok() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let rest = b"127.0.0.1 1 2\r\nGET / HTTP/1.1\r\nHost: one.test\r\n\r\n";
    stream.write_all(rest).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("Connection: close\r\n") && answer.ends_with("\r\n\r\nin"));
    server.quit();
}

/// A name behind the address of a server with an old version of TLS gets that only if its own server
/// has it too, and a suite for it, whether the handshake or a request names it.
#[test]
fn an_old_version_needs_the_server_itself() {
    let [own, through] = [port(), port()];
    let server = |name: &str, versions: &str, suites: &str| {
        format!(
            "server {{ listen 127.0.0.1:{own} ssl; server_name {name}; ssl_protocols {versions};
            ssl_ciphers {suites}:@SECLEVEL=0; return 200 $ssl_protocol; }}\n"
        )
    };
    let servers = [
        server("old.test", "TLSv1 TLSv1.2", "DEFAULT"),
        server("new.test", "TLSv1.2 TLSv1.3", "DEFAULT"),
        server("also.test", "TLSv1 TLSv1.2", "DEFAULT"),
        server("suites.test", "TLSv1 TLSv1.2", "AESGCM"),
    ];
    let blocks = format!(
        "http {{ access_log off; ssl_certificate {PEM}; ssl_certificate_key {PEM};
        client_body_temp_path a; proxy_temp_path b; fastcgi_temp_path c; uwsgi_temp_path d;
        scgi_temp_path e; proxy_ssl_ciphers DEFAULT:@SECLEVEL=0; proxy_set_header Host $arg_to;
        {} server {{ listen 127.0.0.1:{through};
        location /old {{ proxy_ssl_protocols TLSv1; proxy_pass https://127.0.0.1:{own}; }}
        location /now {{ proxy_ssl_protocols TLSv1.2; proxy_pass https://127.0.0.1:{own}; }} }} }}",
        servers.concat()
    );
    let _server = Server::new("old-versions", &blocks, own);
    for (path, to, code) in [
        ("old", "old.test", 200),
        ("old", "other.test", 200),
        ("old", "new.test", 421),
        ("old", "also.test", 200),
        ("old", "suites.test", 421),
        ("now", "new.test", 200),
        ("now", "suites.test", 200),
    ] {
        let mut stream = connect(through);
        write!(stream, "GET /{path}?to={to} HTTP/1.0\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(
            answer[9..].starts_with(&code.to_string()),
            "{path} {to}: {answer}"
        );
    }
    for (name, is_right) in [
        ("old.test", true),
        ("other.test", true),
        ("new.test", false),
        ("also.test", true),
        ("suites.test", false),
    ] {
        // As a client of TLS 1.0 has it, with three suites of that time.
        let mut hello = hello(name, 0);
        hello[9..11].copy_from_slice(&[3, 1]);
        hello.splice(44..48, [0, 6, 0xc0, 0x14, 0xc0, 0x0a, 0, 0x35]);
        hello[4] += 4;
        hello[8] += 4;
        let mut stream = connect(own);
        stream.write_all(&hello).unwrap();
        let mut start = [0; 7];
        stream.read_exact(&mut start).unwrap();
        match is_right {
            true => assert_eq!(start[..3], [22, 3, 1], "{name}"),
            // protocol_version, which ends it.
            false => assert_eq!((start[0], &start[5..]), (21, &[2, 70][..]), "{name}"),
        }
    }
}
